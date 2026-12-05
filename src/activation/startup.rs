//! Fail-closed startup recovery planning from persisted journal state.
//!
//! This module provides fail-closed recovery planning and an integrated startup
//! entry point that executes recovery before the application is exposed.

use std::{error::Error, fmt};

use crate::{
    activation::{
        coordinator::{ActivationCoordinator, ActivationCoordinatorError},
        recovery_executor::{
            ActivationRecoveryHost, RecoveryExecutionError, RecoveryOutcome, execute_recovery,
        },
    },
    journal_store::{JournalRepository, JournalRepositoryError, JournalStore},
    recovery::{RecoveryError, RecoveryPlan, reconcile_recovery},
};

#[derive(Debug, PartialEq, Eq)]
pub enum StartupRecoveryError<E> {
    MissingJournal,
    Journal(JournalRepositoryError<E>),
    Reconciliation(RecoveryError),
}

impl<E: fmt::Display> fmt::Display for StartupRecoveryError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingJournal => formatter.write_str("activation journal is missing"),
            Self::Journal(error) => {
                write!(formatter, "startup journal validation failed: {error}")
            }
            Self::Reconciliation(error) => {
                write!(formatter, "startup recovery reconciliation failed: {error}")
            }
        }
    }
}

impl<E: Error + 'static> Error for StartupRecoveryError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::MissingJournal => None,
            Self::Journal(error) => Some(error),
            Self::Reconciliation(error) => Some(error),
        }
    }
}

/// Errors returned while restoring and executing startup recovery.
#[derive(Debug, PartialEq, Eq)]
pub enum StartupExecutionError<S, H> {
    Coordinator(ActivationCoordinatorError<S>),
    Recovery(RecoveryExecutionError<S, H>),
}

impl<S: fmt::Display, H: fmt::Display> fmt::Display for StartupExecutionError<S, H> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Coordinator(error) => {
                write!(formatter, "startup coordinator restore failed: {error}")
            }
            Self::Recovery(error) => {
                write!(formatter, "startup recovery execution failed: {error}")
            }
        }
    }
}

impl<S: Error + 'static, H: Error + 'static> Error for StartupExecutionError<S, H> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Coordinator(error) => Some(error),
            Self::Recovery(error) => Some(error),
        }
    }
}

/// Result type for the integrated startup recovery entry point.
pub type StartupRecoveryResult<S, H> = Result<
    (ActivationCoordinator<S>, RecoveryOutcome),
    StartupExecutionError<
        <S as JournalStore>::Error,
        <H as crate::activation::executor::ActivationHost>::Error,
    >,
>;

/// Restores the durable coordinator and completes recovery before the caller
/// makes the application available.
///
/// The returned coordinator is ready for subsequent activation work. Any
/// restoration, host observation, health-check, or journal error is returned
/// without permitting the caller to treat startup as recovered.
pub fn recover_startup<S, H>(
    repository: JournalRepository<S>,
    host: &mut H,
) -> StartupRecoveryResult<S, H>
where
    S: JournalStore,
    H: ActivationRecoveryHost,
{
    let mut coordinator =
        ActivationCoordinator::restore(repository).map_err(StartupExecutionError::Coordinator)?;
    let outcome =
        execute_recovery(&mut coordinator, host).map_err(StartupExecutionError::Recovery)?;
    Ok((coordinator, outcome))
}

/// Loads the persisted journal and produces a recovery plan for startup.
///
/// A missing, unreadable, oversized, malformed, or inconsistent journal is an
/// error. The caller must not start the updated application or guess a release
/// when this function fails. The host supplies the observed active release
/// from a trusted platform-specific source.
pub fn plan_startup_recovery<S: JournalStore>(
    repository: &mut JournalRepository<S>,
    observed_active: Option<&str>,
) -> Result<RecoveryPlan, StartupRecoveryError<S::Error>> {
    let snapshot = repository
        .load()
        .map_err(StartupRecoveryError::Journal)?
        .ok_or(StartupRecoveryError::MissingJournal)?;

    reconcile_recovery(&snapshot, observed_active).map_err(StartupRecoveryError::Reconciliation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        activation::{
            ActivationJournal, ActivationPhase, executor::ActivationHost,
            recovery_executor::ActivationRecoveryHost,
        },
        journal::encode_snapshot,
    };
    use std::convert::Infallible;

    struct MemoryStore {
        bytes: Option<Vec<u8>>,
    }

    impl JournalStore for MemoryStore {
        type Error = Infallible;

        fn load(&mut self, _max_bytes: usize) -> Result<Option<Vec<u8>>, Self::Error> {
            Ok(self.bytes.clone())
        }

        fn compare_and_store(
            &mut self,
            _expected_generation: Option<u64>,
            encoded_snapshot: &[u8],
        ) -> Result<(), Self::Error> {
            self.bytes = Some(encoded_snapshot.to_vec());
            Ok(())
        }
    }

    fn repository(bytes: Option<Vec<u8>>) -> JournalRepository<MemoryStore> {
        JournalRepository::new(MemoryStore { bytes })
    }

    #[test]
    fn plans_recovery_from_a_valid_persisted_journal() -> Result<(), Box<dyn Error>> {
        let snapshot = ActivationJournal::prepare(None, "candidate")?.snapshot();
        let bytes = encode_snapshot(&snapshot)?;
        let mut repository = repository(Some(bytes));

        assert_eq!(
            plan_startup_recovery(&mut repository, None)?,
            RecoveryPlan::DiscardCandidate {
                candidate: "candidate".to_owned(),
                keep_active: None,
            }
        );
        Ok(())
    }

    #[derive(Default)]
    struct StartupHost {
        active: Option<String>,
        discarded: Vec<String>,
    }

    impl ActivationHost for StartupHost {
        type Error = Infallible;

        fn active_release(&mut self) -> Result<Option<String>, Self::Error> {
            Ok(self.active.clone())
        }

        fn activate(&mut self, candidate: &str) -> Result<(), Self::Error> {
            self.active = Some(candidate.to_owned());
            Ok(())
        }

        fn health_check(&mut self, _candidate: &str) -> Result<bool, Self::Error> {
            Ok(true)
        }

        fn restore(&mut self, previous: Option<&str>) -> Result<(), Self::Error> {
            self.active = previous.map(str::to_owned);
            Ok(())
        }
    }

    impl ActivationRecoveryHost for StartupHost {
        fn discard_candidate(&mut self, candidate: &str) -> Result<(), Self::Error> {
            self.discarded.push(candidate.to_owned());
            Ok(())
        }
    }

    #[test]
    fn recovery_entry_point_restores_and_executes_before_returning() -> Result<(), Box<dyn Error>> {
        let snapshot = ActivationJournal::prepare(None, "candidate")?.snapshot();
        let repository = repository(Some(encode_snapshot(&snapshot)?));
        let mut host = StartupHost::default();

        let (coordinator, outcome) = recover_startup(repository, &mut host)?;

        assert_eq!(outcome, RecoveryOutcome::CandidateDiscarded);
        assert_eq!(host.discarded, vec!["candidate"]);
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::Prepared { .. }
        ));
        Ok(())
    }

    #[test]
    fn missing_journal_fails_closed() {
        let mut repository = repository(None);
        assert_eq!(
            plan_startup_recovery(&mut repository, None),
            Err(StartupRecoveryError::MissingJournal)
        );
    }

    #[test]
    fn corrupt_journal_is_not_treated_as_missing() {
        let mut repository = repository(Some(vec![0; 8]));
        assert!(matches!(
            plan_startup_recovery(&mut repository, None),
            Err(StartupRecoveryError::Journal(
                JournalRepositoryError::Codec(_)
            ))
        ));
    }

    #[test]
    fn unexpected_active_release_fails_closed() -> Result<(), Box<dyn Error>> {
        let snapshot = ActivationJournal::prepare(None, "candidate")?.snapshot();
        let bytes = encode_snapshot(&snapshot)?;
        let mut repository = repository(Some(bytes));

        assert_eq!(
            plan_startup_recovery(&mut repository, Some("unexpected")),
            Err(StartupRecoveryError::Reconciliation(
                RecoveryError::ActiveReleaseMismatch
            ))
        );
        Ok(())
    }

    #[test]
    fn oversized_journal_fails_closed() {
        let mut repository = repository(Some(vec![0; 513]));
        assert_eq!(
            plan_startup_recovery(&mut repository, None),
            Err(StartupRecoveryError::Journal(
                JournalRepositoryError::PayloadTooLarge
            ))
        );
    }
}
