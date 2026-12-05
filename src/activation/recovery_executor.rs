//! Executes validated startup recovery plans through the host boundary.
//!
//! Host operations must be bounded and idempotent. Uncertain operations remain
//! represented by the last durable journal phase and are reconciled next startup.

use std::{error::Error, fmt};

use crate::{
    activation::{
        ActivationPhase,
        coordinator::{ActivationCoordinator, ActivationCoordinatorError},
        executor::ActivationHost,
        recovery::{RecoveryError, RecoveryPlan, reconcile_recovery},
    },
    journal_store::JournalStore,
};

/// Additional host operation required to finish a prepared-but-unstarted update.
/// Candidate discard must be idempotent because Prepared remains journaled.
pub trait ActivationRecoveryHost: ActivationHost {
    fn discard_candidate(&mut self, candidate: &str) -> Result<(), Self::Error>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryOutcome {
    CandidateDiscarded,
    RolledBack,
    Committed,
    KeptCommitted,
    KeptRolledBack,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RecoveryExecutionError<S, H> {
    Coordinator(ActivationCoordinatorError<S>),
    Host(H),
    Reconciliation(RecoveryError),
    ActiveReleaseMismatch,
    InvalidPhase,
}

impl<S: fmt::Display, H: fmt::Display> fmt::Display for RecoveryExecutionError<S, H> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Coordinator(error) => write!(f, "recovery journal update failed: {error}"),
            Self::Host(error) => write!(f, "recovery host operation failed: {error}"),
            Self::Reconciliation(error) => write!(f, "recovery reconciliation failed: {error}"),
            Self::ActiveReleaseMismatch => {
                f.write_str("host active release did not confirm restoration")
            }
            Self::InvalidPhase => f.write_str("recovery plan does not match the activation phase"),
        }
    }
}

impl<S: Error + 'static, H: Error + 'static> Error for RecoveryExecutionError<S, H> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Coordinator(error) => Some(error),
            Self::Host(error) => Some(error),
            Self::Reconciliation(error) => Some(error),
            Self::ActiveReleaseMismatch | Self::InvalidPhase => None,
        }
    }
}

/// Executes recovery for an already-restored activation coordinator.
///
/// Rollback intent is persisted before restoration. The host's active release
/// is observed again before RolledBack is persisted. Host errors are not retried
/// in this call because an error may follow a completed side effect.
pub fn execute_recovery<S, H>(
    coordinator: &mut ActivationCoordinator<S>,
    host: &mut H,
) -> Result<RecoveryOutcome, RecoveryExecutionError<S::Error, H::Error>>
where
    S: JournalStore,
    H: ActivationRecoveryHost,
{
    let observed = host
        .active_release()
        .map_err(RecoveryExecutionError::Host)?;
    let plan = reconcile_recovery(&coordinator.snapshot(), observed.as_deref())
        .map_err(RecoveryExecutionError::Reconciliation)?;

    match plan {
        RecoveryPlan::DiscardCandidate { candidate, .. } => {
            if !matches!(coordinator.phase(), ActivationPhase::Prepared { .. }) {
                return Err(RecoveryExecutionError::InvalidPhase);
            }
            host.discard_candidate(&candidate)
                .map_err(RecoveryExecutionError::Host)?;
            Ok(RecoveryOutcome::CandidateDiscarded)
        }
        RecoveryPlan::RestorePrevious { previous, .. } => {
            if !matches!(coordinator.phase(), ActivationPhase::Switching { .. }) {
                return Err(RecoveryExecutionError::InvalidPhase);
            }
            coordinator
                .begin_recovery_rollback()
                .map_err(RecoveryExecutionError::Coordinator)?;
            restore_and_confirm(coordinator, host, previous.as_deref())?;
            Ok(RecoveryOutcome::RolledBack)
        }
        RecoveryPlan::RunHealthCheck {
            candidate,
            previous,
        } => {
            if !matches!(
                coordinator.phase(),
                ActivationPhase::AwaitingHealthCheck { .. }
            ) {
                return Err(RecoveryExecutionError::InvalidPhase);
            }
            if host
                .health_check(&candidate)
                .map_err(RecoveryExecutionError::Host)?
            {
                coordinator
                    .commit()
                    .map_err(RecoveryExecutionError::Coordinator)?;
                return Ok(RecoveryOutcome::Committed);
            }
            coordinator
                .begin_rollback()
                .map_err(RecoveryExecutionError::Coordinator)?;
            restore_and_confirm(coordinator, host, previous.as_deref())?;
            Ok(RecoveryOutcome::RolledBack)
        }
        RecoveryPlan::CompleteRollback { previous, .. } => {
            if !matches!(coordinator.phase(), ActivationPhase::RollingBack { .. }) {
                return Err(RecoveryExecutionError::InvalidPhase);
            }
            restore_and_confirm(coordinator, host, previous.as_deref())?;
            Ok(RecoveryOutcome::RolledBack)
        }
        RecoveryPlan::KeepCommitted { .. } => {
            if !matches!(coordinator.phase(), ActivationPhase::Committed { .. }) {
                return Err(RecoveryExecutionError::InvalidPhase);
            }
            Ok(RecoveryOutcome::KeptCommitted)
        }
        RecoveryPlan::KeepRolledBack { .. } => {
            if !matches!(coordinator.phase(), ActivationPhase::RolledBack { .. }) {
                return Err(RecoveryExecutionError::InvalidPhase);
            }
            Ok(RecoveryOutcome::KeptRolledBack)
        }
    }
}

fn restore_and_confirm<S, H>(
    coordinator: &mut ActivationCoordinator<S>,
    host: &mut H,
    previous: Option<&str>,
) -> Result<(), RecoveryExecutionError<S::Error, H::Error>>
where
    S: JournalStore,
    H: ActivationRecoveryHost,
{
    host.restore(previous)
        .map_err(RecoveryExecutionError::Host)?;
    let observed = host
        .active_release()
        .map_err(RecoveryExecutionError::Host)?;
    if observed.as_deref() != previous {
        return Err(RecoveryExecutionError::ActiveReleaseMismatch);
    }
    coordinator
        .confirm_rollback()
        .map_err(RecoveryExecutionError::Coordinator)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal_store::JournalRepository;
    use std::{convert::Infallible, error::Error};

    #[derive(Default)]
    struct MemoryStore {
        bytes: Option<Vec<u8>>,
        generation: Option<u64>,
    }

    impl JournalStore for MemoryStore {
        type Error = Infallible;

        fn load(&mut self, _max_bytes: usize) -> Result<Option<Vec<u8>>, Self::Error> {
            Ok(self.bytes.clone())
        }

        fn compare_and_store(
            &mut self,
            expected_generation: Option<u64>,
            encoded_snapshot: &[u8],
        ) -> Result<(), Self::Error> {
            if self.generation == expected_generation {
                self.generation = Some(expected_generation.map_or(0, |value| value + 1));
                self.bytes = Some(encoded_snapshot.to_vec());
            }
            Ok(())
        }
    }

    #[derive(Default)]
    struct Host {
        active: Option<String>,
        healthy: bool,
        discarded: Vec<String>,
        restores: usize,
        reject_restore: bool,
    }

    impl ActivationHost for Host {
        type Error = Infallible;

        fn active_release(&mut self) -> Result<Option<String>, Self::Error> {
            Ok(self.active.clone())
        }

        fn activate(&mut self, candidate: &str) -> Result<(), Self::Error> {
            self.active = Some(candidate.to_owned());
            Ok(())
        }

        fn health_check(&mut self, _candidate: &str) -> Result<bool, Self::Error> {
            Ok(self.healthy)
        }

        fn restore(&mut self, previous: Option<&str>) -> Result<(), Self::Error> {
            self.restores += 1;
            if !self.reject_restore {
                self.active = previous.map(str::to_owned);
            }
            Ok(())
        }
    }

    impl ActivationRecoveryHost for Host {
        fn discard_candidate(&mut self, candidate: &str) -> Result<(), Self::Error> {
            self.discarded.push(candidate.to_owned());
            Ok(())
        }
    }

    fn prepared(
        previous: Option<&str>,
    ) -> Result<ActivationCoordinator<MemoryStore>, Box<dyn Error>> {
        Ok(ActivationCoordinator::prepare(
            JournalRepository::new(MemoryStore::default()),
            previous,
            "candidate",
        )?)
    }

    #[test]
    fn prepared_recovery_discards_candidate() -> Result<(), Box<dyn Error>> {
        let mut coordinator = prepared(Some("previous"))?;
        let mut host = Host {
            active: Some("previous".to_owned()),
            ..Host::default()
        };
        assert_eq!(
            execute_recovery(&mut coordinator, &mut host)?,
            RecoveryOutcome::CandidateDiscarded
        );
        assert_eq!(host.discarded, vec!["candidate"]);
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::Prepared { .. }
        ));
        Ok(())
    }

    #[test]
    fn switching_recovery_persists_rollback_before_restore() -> Result<(), Box<dyn Error>> {
        let mut coordinator = prepared(Some("previous"))?;
        coordinator.begin_switch()?;
        let mut host = Host {
            active: Some("candidate".to_owned()),
            ..Host::default()
        };
        assert_eq!(
            execute_recovery(&mut coordinator, &mut host)?,
            RecoveryOutcome::RolledBack
        );
        assert_eq!(host.active.as_deref(), Some("previous"));
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::RolledBack { .. }
        ));
        Ok(())
    }

    #[test]
    fn healthy_candidate_is_committed() -> Result<(), Box<dyn Error>> {
        let mut coordinator = prepared(Some("previous"))?;
        coordinator.begin_switch()?;
        coordinator.confirm_switched()?;
        let mut host = Host {
            active: Some("candidate".to_owned()),
            healthy: true,
            ..Host::default()
        };
        assert_eq!(
            execute_recovery(&mut coordinator, &mut host)?,
            RecoveryOutcome::Committed
        );
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::Committed { .. }
        ));
        Ok(())
    }

    #[test]
    fn unhealthy_candidate_is_restored_and_confirmed() -> Result<(), Box<dyn Error>> {
        let mut coordinator = prepared(Some("previous"))?;
        coordinator.begin_switch()?;
        coordinator.confirm_switched()?;
        let mut host = Host {
            active: Some("candidate".to_owned()),
            ..Host::default()
        };
        assert_eq!(
            execute_recovery(&mut coordinator, &mut host)?,
            RecoveryOutcome::RolledBack
        );
        assert_eq!(host.active.as_deref(), Some("previous"));
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::RolledBack { .. }
        ));
        Ok(())
    }

    #[test]
    fn rollback_recovery_is_idempotently_completed() -> Result<(), Box<dyn Error>> {
        let mut coordinator = prepared(Some("previous"))?;
        coordinator.begin_switch()?;
        coordinator.confirm_switched()?;
        coordinator.begin_rollback()?;
        let mut host = Host {
            active: Some("candidate".to_owned()),
            ..Host::default()
        };
        assert_eq!(
            execute_recovery(&mut coordinator, &mut host)?,
            RecoveryOutcome::RolledBack
        );
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::RolledBack { .. }
        ));
        Ok(())
    }

    #[test]
    fn unexpected_active_release_fails_closed() -> Result<(), Box<dyn Error>> {
        let mut coordinator = prepared(Some("previous"))?;
        coordinator.begin_switch()?;
        let mut host = Host {
            active: Some("unexpected".to_owned()),
            ..Host::default()
        };
        assert!(matches!(
            execute_recovery(&mut coordinator, &mut host),
            Err(RecoveryExecutionError::Reconciliation(
                RecoveryError::ActiveReleaseMismatch
            ))
        ));
        assert_eq!(host.restores, 0);
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::Switching { .. }
        ));
        Ok(())
    }

    #[test]
    fn restoration_must_be_observed_before_confirmation() -> Result<(), Box<dyn Error>> {
        let mut coordinator = prepared(Some("previous"))?;
        coordinator.begin_switch()?;
        let mut host = Host {
            active: Some("candidate".to_owned()),
            reject_restore: true,
            ..Host::default()
        };
        assert!(matches!(
            execute_recovery(&mut coordinator, &mut host),
            Err(RecoveryExecutionError::ActiveReleaseMismatch)
        ));
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::RollingBack { .. }
        ));
        Ok(())
    }
}
