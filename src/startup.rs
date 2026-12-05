//! Fail-closed startup recovery planning from persisted journal state.
//!
//! This module loads and validates the journal before reconciling it with the
//! host's observed active release. It never performs platform side effects.

use std::{error::Error, fmt};

use crate::{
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
    use crate::{activation::ActivationJournal, journal::encode_snapshot};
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
