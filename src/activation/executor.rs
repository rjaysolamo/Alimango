//! Bounded orchestration of host activation operations and durable journal transitions.
//!
//! The host owns platform-specific switching, observation, health checks, and
//! restoration. This module enforces ordering but does not provide platform
//! atomicity, locking, or durability beyond the host contracts.

use std::{error::Error, fmt};

use crate::{
    activation::{
        ActivationPhase,
        coordinator::{ActivationCoordinator, ActivationCoordinatorError},
    },
    journal_store::JournalStore,
};

/// Platform operations required by the activation executor.
///
/// Implementations must make each operation bounded and idempotent. Returning
/// an error does not prove that a side effect did not occur; callers must use
/// startup recovery before attempting another activation.
pub trait ActivationHost {
    type Error: Error;

    /// Returns the trusted identifier of the currently active release.
    fn active_release(&mut self) -> Result<Option<String>, Self::Error>;

    /// Activates the staged candidate and reports success only when the host
    /// considers the active-release change durable.
    fn activate(&mut self, candidate: &str) -> Result<(), Self::Error>;

    /// Runs a bounded health check against the active candidate.
    fn health_check(&mut self, candidate: &str) -> Result<bool, Self::Error>;

    /// Restores the previous release, or deactivates the candidate for a
    /// first install. Success means restoration is durable.
    fn restore(&mut self, previous: Option<&str>) -> Result<(), Self::Error>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationOutcome {
    Committed,
    RolledBack,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ActivationExecutionError<StoreError, HostError> {
    Coordinator(ActivationCoordinatorError<StoreError>),
    Host(HostError),
    ActiveReleaseMismatch,
    InvalidPhase,
}

impl<S: fmt::Display, H: fmt::Display> fmt::Display for ActivationExecutionError<S, H> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Coordinator(error) => {
                write!(formatter, "activation coordination failed: {error}")
            }
            Self::Host(error) => write!(formatter, "host activation operation failed: {error}"),
            Self::ActiveReleaseMismatch => {
                formatter.write_str("host active release does not match prepared activation state")
            }
            Self::InvalidPhase => {
                formatter.write_str("activation execution requires a prepared journal")
            }
        }
    }
}

impl<S: Error + 'static, H: Error + 'static> Error for ActivationExecutionError<S, H> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Coordinator(error) => Some(error),
            Self::Host(error) => Some(error),
            Self::ActiveReleaseMismatch | Self::InvalidPhase => None,
        }
    }
}

/// Executes one prepared activation transaction.
///
/// Ordering is fail-closed:
/// 1. Verify the host still reports the previously prepared active release.
/// 2. Persist switch intent.
/// 3. Ask the host to activate the candidate.
/// 4. Persist the switched state.
/// 5. Run the host health check.
/// 6. Commit on success, otherwise persist rollback intent, restore, and confirm.
///
/// If a host operation or journal write fails, the last successfully persisted
/// phase is retained for startup recovery. A host error may be ambiguous about
/// whether its side effect occurred; this function never guesses or retries it.
pub fn execute_activation<S, H>(
    coordinator: &mut ActivationCoordinator<S>,
    host: &mut H,
) -> Result<ActivationOutcome, ActivationExecutionError<S::Error, H::Error>>
where
    S: JournalStore,
    H: ActivationHost,
{
    let (previous, candidate) = match coordinator.phase() {
        ActivationPhase::Prepared {
            previous,
            candidate,
        } => (previous.clone(), candidate.clone()),
        _ => return Err(ActivationExecutionError::InvalidPhase),
    };

    let observed = host
        .active_release()
        .map_err(ActivationExecutionError::Host)?;
    if observed != previous {
        return Err(ActivationExecutionError::ActiveReleaseMismatch);
    }

    coordinator
        .begin_switch()
        .map_err(ActivationExecutionError::Coordinator)?;
    host.activate(&candidate)
        .map_err(ActivationExecutionError::Host)?;
    let observed = host
        .active_release()
        .map_err(ActivationExecutionError::Host)?;
    if observed.as_deref() != Some(candidate.as_str()) {
        return Err(ActivationExecutionError::ActiveReleaseMismatch);
    }
    coordinator
        .confirm_switched()
        .map_err(ActivationExecutionError::Coordinator)?;

    let healthy = host
        .health_check(&candidate)
        .map_err(ActivationExecutionError::Host)?;
    if healthy {
        coordinator
            .commit()
            .map_err(ActivationExecutionError::Coordinator)?;
        return Ok(ActivationOutcome::Committed);
    }

    coordinator
        .begin_rollback()
        .map_err(ActivationExecutionError::Coordinator)?;
    host.restore(previous.as_deref())
        .map_err(ActivationExecutionError::Host)?;
    let observed = host
        .active_release()
        .map_err(ActivationExecutionError::Host)?;
    if observed != previous {
        return Err(ActivationExecutionError::ActiveReleaseMismatch);
    }
    coordinator
        .confirm_rollback()
        .map_err(ActivationExecutionError::Coordinator)?;

    Ok(ActivationOutcome::RolledBack)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        activation::coordinator::ActivationCoordinator, journal::decode_snapshot,
        journal_store::JournalRepository,
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum StoreError {
        Conflict,
        Failed,
    }

    impl fmt::Display for StoreError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(match self {
                Self::Conflict => "generation conflict",
                Self::Failed => "simulated storage failure",
            })
        }
    }

    impl Error for StoreError {}

    #[derive(Default)]
    struct MemoryStore {
        bytes: Option<Vec<u8>>,
    }

    impl JournalStore for MemoryStore {
        type Error = StoreError;

        fn load(&mut self, max_bytes: usize) -> Result<Option<Vec<u8>>, Self::Error> {
            if self
                .bytes
                .as_ref()
                .is_some_and(|bytes| bytes.len() > max_bytes)
            {
                return Err(StoreError::Failed);
            }
            Ok(self.bytes.clone())
        }

        fn compare_and_store(
            &mut self,
            expected_generation: Option<u64>,
            encoded_snapshot: &[u8],
        ) -> Result<(), Self::Error> {
            let actual = self
                .bytes
                .as_deref()
                .map(decode_snapshot)
                .transpose()
                .map_err(|_| StoreError::Conflict)?
                .map(|snapshot| snapshot.generation);
            if actual != expected_generation {
                return Err(StoreError::Conflict);
            }
            self.bytes = Some(encoded_snapshot.to_vec());
            Ok(())
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum HostError {
        ActivationFailed,
        RestoreFailed,
    }

    impl fmt::Display for HostError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(match self {
                Self::ActivationFailed => "activation failed",
                Self::RestoreFailed => "restoration failed",
            })
        }
    }

    impl Error for HostError {}

    struct FakeHost {
        active: Option<String>,
        healthy: bool,
        fail_activation: bool,
        fail_restore: bool,
        activation_mismatch: bool,
        restore_mismatch: bool,
    }

    impl ActivationHost for FakeHost {
        type Error = HostError;

        fn active_release(&mut self) -> Result<Option<String>, Self::Error> {
            Ok(self.active.clone())
        }

        fn activate(&mut self, candidate: &str) -> Result<(), Self::Error> {
            if self.fail_activation {
                return Err(HostError::ActivationFailed);
            }
            self.active = if self.activation_mismatch {
                Some("unexpected".to_owned())
            } else {
                Some(candidate.to_owned())
            };
            Ok(())
        }

        fn health_check(&mut self, _candidate: &str) -> Result<bool, Self::Error> {
            Ok(self.healthy)
        }

        fn restore(&mut self, previous: Option<&str>) -> Result<(), Self::Error> {
            if self.fail_restore {
                return Err(HostError::RestoreFailed);
            }
            self.active = if self.restore_mismatch {
                Some("unexpected".to_owned())
            } else {
                previous.map(str::to_owned)
            };
            Ok(())
        }
    }

    fn coordinator()
    -> Result<ActivationCoordinator<MemoryStore>, ActivationCoordinatorError<StoreError>> {
        ActivationCoordinator::prepare(
            JournalRepository::new(MemoryStore::default()),
            Some("stable-1"),
            "candidate-2",
        )
    }

    fn host(healthy: bool) -> FakeHost {
        FakeHost {
            active: Some("stable-1".to_owned()),
            healthy,
            fail_activation: false,
            fail_restore: false,
            activation_mismatch: false,
            restore_mismatch: false,
        }
    }

    #[test]
    fn commits_only_after_host_health_check_succeeds() -> Result<(), Box<dyn Error>> {
        let mut coordinator = coordinator()?;
        let mut host = host(true);
        assert_eq!(
            execute_activation(&mut coordinator, &mut host)?,
            ActivationOutcome::Committed
        );
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::Committed { .. }
        ));
        assert_eq!(host.active.as_deref(), Some("candidate-2"));
        Ok(())
    }

    #[test]
    fn failed_health_check_restores_previous_release() -> Result<(), Box<dyn Error>> {
        let mut coordinator = coordinator()?;
        let mut host = host(false);
        assert_eq!(
            execute_activation(&mut coordinator, &mut host)?,
            ActivationOutcome::RolledBack
        );
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::RolledBack { .. }
        ));
        assert_eq!(host.active.as_deref(), Some("stable-1"));
        Ok(())
    }

    #[test]
    fn host_activation_error_leaves_switching_for_recovery() -> Result<(), Box<dyn Error>> {
        let mut coordinator = coordinator()?;
        let mut host = host(true);
        host.fail_activation = true;
        assert!(matches!(
            execute_activation(&mut coordinator, &mut host),
            Err(ActivationExecutionError::Host(HostError::ActivationFailed))
        ));
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::Switching { .. }
        ));
        Ok(())
    }

    #[test]
    fn activation_result_is_verified_before_health_check() -> Result<(), Box<dyn Error>> {
        let mut coordinator = coordinator()?;
        let mut host = host(true);
        host.activation_mismatch = true;
        assert_eq!(
            execute_activation(&mut coordinator, &mut host),
            Err(ActivationExecutionError::ActiveReleaseMismatch)
        );
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::Switching { .. }
        ));
        Ok(())
    }

    #[test]
    fn restoration_result_is_verified_before_rollback_confirmation()
    -> Result<(), Box<dyn Error>> {
        let mut coordinator = coordinator()?;
        let mut host = host(false);
        host.restore_mismatch = true;
        assert_eq!(
            execute_activation(&mut coordinator, &mut host),
            Err(ActivationExecutionError::ActiveReleaseMismatch)
        );
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::RollingBack { .. }
        ));
        Ok(())
    }

    #[test]
    fn unexpected_active_release_fails_before_switch_intent() -> Result<(), Box<dyn Error>> {
        let mut coordinator = coordinator()?;
        let mut host = host(true);
        host.active = Some("unexpected".to_owned());
        assert_eq!(
            execute_activation(&mut coordinator, &mut host),
            Err(ActivationExecutionError::ActiveReleaseMismatch)
        );
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::Prepared { .. }
        ));
        Ok(())
    }

    #[test]
    fn failed_restore_leaves_rollback_intent_for_recovery() -> Result<(), Box<dyn Error>> {
        let mut coordinator = coordinator()?;
        let mut host = host(false);
        host.fail_restore = true;
        assert!(matches!(
            execute_activation(&mut coordinator, &mut host),
            Err(ActivationExecutionError::Host(HostError::RestoreFailed))
        ));
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::RollingBack { .. }
        ));
        Ok(())
    }
}
