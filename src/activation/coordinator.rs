//! Durable activation journal coordination.
//!
//! This module persists each state transition before exposing it to the host.
//! Platform side effects remain the responsibility of the host adapter.

use std::{error::Error, fmt};

use crate::{
    activation::{ActivationError, ActivationJournal, ActivationPhase, ActivationSnapshot},
    journal_store::{JournalRepository, JournalRepositoryError, JournalStore},
};

#[derive(Debug, PartialEq, Eq)]
pub enum ActivationCoordinatorError<E> {
    MissingJournal,
    Activation(ActivationError),
    Journal(JournalRepositoryError<E>),
}

impl<E: fmt::Display> fmt::Display for ActivationCoordinatorError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingJournal => formatter.write_str("activation journal is missing"),
            Self::Activation(error) => {
                write!(formatter, "activation transition failed: {error}")
            }
            Self::Journal(error) => {
                write!(formatter, "activation journal persistence failed: {error}")
            }
        }
    }
}

impl<E: Error + 'static> Error for ActivationCoordinatorError<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::MissingJournal => None,
            Self::Activation(error) => Some(error),
            Self::Journal(error) => Some(error),
        }
    }
}

/// Coordinates journal transitions with the M8 generation-aware repository.
///
/// A transition becomes visible in memory only after its snapshot is accepted
/// by the host store. The host must perform the associated platform side effect
/// between the corresponding intent and confirmation methods.
pub struct ActivationCoordinator<S> {
    journal: ActivationJournal,
    repository: JournalRepository<S>,
}

impl<S: JournalStore> ActivationCoordinator<S> {
    /// Creates and durably stores generation zero before activation can begin.
    pub fn prepare(
        mut repository: JournalRepository<S>,
        previous: Option<&str>,
        candidate: &str,
    ) -> Result<Self, ActivationCoordinatorError<S::Error>> {
        let journal = ActivationJournal::prepare(previous, candidate)
            .map_err(ActivationCoordinatorError::Activation)?;
        repository
            .save(None, &journal.snapshot())
            .map_err(ActivationCoordinatorError::Journal)?;
        Ok(Self {
            journal,
            repository,
        })
    }

    /// Restores a coordinator only from an existing, validated journal.
    pub fn restore(
        mut repository: JournalRepository<S>,
    ) -> Result<Self, ActivationCoordinatorError<S::Error>> {
        let snapshot = repository
            .load()
            .map_err(ActivationCoordinatorError::Journal)?
            .ok_or(ActivationCoordinatorError::MissingJournal)?;
        let journal =
            ActivationJournal::restore(snapshot).map_err(ActivationCoordinatorError::Activation)?;
        Ok(Self {
            journal,
            repository,
        })
    }

    pub fn snapshot(&self) -> ActivationSnapshot {
        self.journal.snapshot()
    }

    pub fn phase(&self) -> &ActivationPhase {
        self.journal.phase()
    }

    /// Persists Switching before the host changes the active-release reference.
    pub fn begin_switch(&mut self) -> Result<(), ActivationCoordinatorError<S::Error>> {
        self.transition(ActivationJournal::begin_switch)
    }

    /// Persists AwaitingHealthCheck after the host durably activates the candidate.
    pub fn confirm_switched(&mut self) -> Result<(), ActivationCoordinatorError<S::Error>> {
        self.transition(ActivationJournal::confirm_switched)
    }

    /// Persists Committed after the host's bounded health check succeeds.
    pub fn commit(&mut self) -> Result<(), ActivationCoordinatorError<S::Error>> {
        self.transition(ActivationJournal::commit)
    }

    /// Persists RollingBack before the host restores or deactivates the candidate.
    pub fn begin_rollback(&mut self) -> Result<(), ActivationCoordinatorError<S::Error>> {
        self.transition(ActivationJournal::begin_rollback)
    }

    /// Persists rollback intent while recovering an interrupted Switching phase.
    pub fn begin_recovery_rollback(&mut self) -> Result<(), ActivationCoordinatorError<S::Error>> {
        self.transition(ActivationJournal::begin_recovery_rollback)
    }

    /// Persists RolledBack after the host confirms restoration is durable.
    pub fn confirm_rollback(&mut self) -> Result<(), ActivationCoordinatorError<S::Error>> {
        self.transition(ActivationJournal::confirm_rollback)
    }

    pub fn into_inner(self) -> S {
        self.repository.into_inner()
    }

    fn transition(
        &mut self,
        apply: fn(&mut ActivationJournal) -> Result<(), ActivationError>,
    ) -> Result<(), ActivationCoordinatorError<S::Error>> {
        let mut next = self.journal.clone();
        apply(&mut next).map_err(ActivationCoordinatorError::Activation)?;
        let expected_generation = self.journal.generation();
        self.repository
            .save(Some(expected_generation), &next.snapshot())
            .map_err(ActivationCoordinatorError::Journal)?;
        self.journal = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::{decode_snapshot, encode_snapshot};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum StoreError {
        Conflict,
        Failed,
    }

    impl fmt::Display for StoreError {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str(match self {
                Self::Conflict => "generation conflict",
                Self::Failed => "simulated durable write failure",
            })
        }
    }

    impl Error for StoreError {}

    #[derive(Default)]
    struct MemoryStore {
        bytes: Option<Vec<u8>>,
        fail_generation: Option<u64>,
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
            let actual_generation = self
                .bytes
                .as_deref()
                .map(decode_snapshot)
                .transpose()
                .map_err(|_| StoreError::Conflict)?
                .map(|snapshot| snapshot.generation);
            if actual_generation != expected_generation {
                return Err(StoreError::Conflict);
            }
            let next = decode_snapshot(encoded_snapshot).map_err(|_| StoreError::Failed)?;
            if self.fail_generation == Some(next.generation) {
                return Err(StoreError::Failed);
            }
            self.bytes = Some(encode_snapshot(&next).map_err(|_| StoreError::Failed)?);
            Ok(())
        }
    }

    fn repository() -> JournalRepository<MemoryStore> {
        JournalRepository::new(MemoryStore::default())
    }

    #[test]
    fn prepare_persists_generation_zero() -> Result<(), Box<dyn Error>> {
        let coordinator = ActivationCoordinator::prepare(repository(), None, "candidate")?;
        assert_eq!(coordinator.snapshot().generation, 0);
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::Prepared { .. }
        ));
        Ok(())
    }

    #[test]
    fn transitions_persist_in_the_required_order() -> Result<(), Box<dyn Error>> {
        let mut coordinator =
            ActivationCoordinator::prepare(repository(), Some("previous"), "candidate")?;
        coordinator.begin_switch()?;
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::Switching { .. }
        ));
        coordinator.confirm_switched()?;
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::AwaitingHealthCheck { .. }
        ));
        coordinator.commit()?;
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::Committed { .. }
        ));
        assert_eq!(coordinator.snapshot().generation, 3);
        Ok(())
    }

    #[test]
    fn failed_persistence_does_not_advance_memory_state() -> Result<(), Box<dyn Error>> {
        let mut repository = repository();
        repository.save(
            None,
            &ActivationJournal::prepare(None, "candidate")?.snapshot(),
        )?;
        let store = repository.into_inner();
        let store = MemoryStore {
            bytes: store.bytes,
            fail_generation: Some(1),
        };
        let mut coordinator = ActivationCoordinator::restore(JournalRepository::new(store))?;
        let before = coordinator.snapshot();

        assert!(matches!(
            coordinator.begin_switch(),
            Err(ActivationCoordinatorError::Journal(
                JournalRepositoryError::Store(StoreError::Failed)
            ))
        ));
        assert_eq!(coordinator.snapshot(), before);
        Ok(())
    }

    #[test]
    fn restore_rejects_missing_journal() {
        assert!(matches!(
            ActivationCoordinator::restore(repository()),
            Err(ActivationCoordinatorError::MissingJournal)
        ));
    }

    #[test]
    fn rollback_transitions_are_persisted() -> Result<(), Box<dyn Error>> {
        let mut coordinator =
            ActivationCoordinator::prepare(repository(), Some("previous"), "candidate")?;
        coordinator.begin_switch()?;
        coordinator.confirm_switched()?;
        coordinator.begin_rollback()?;
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::RollingBack { .. }
        ));
        coordinator.confirm_rollback()?;
        assert!(matches!(
            coordinator.phase(),
            ActivationPhase::RolledBack { .. }
        ));
        assert_eq!(coordinator.snapshot().generation, 4);
        Ok(())
    }
}
