//! Journaled activation state machine and crash-recovery decisions.
//!
//! Hosts persist snapshots before and after platform side effects. The core does
//! not claim that filesystem renames are atomic or durable on every operating system.

pub mod coordinator;
pub mod executor;
pub mod recovery;
pub mod recovery_executor;
pub mod startup;

use std::{error::Error, fmt};

const MAX_RELEASE_ID_LEN: usize = 128;
const JOURNAL_SCHEMA_VERSION: u16 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActivationPhase {
    Prepared {
        previous: Option<String>,
        candidate: String,
    },
    Switching {
        previous: Option<String>,
        candidate: String,
    },
    AwaitingHealthCheck {
        previous: Option<String>,
        candidate: String,
    },
    RollingBack {
        previous: Option<String>,
        rejected: String,
    },
    Committed {
        previous: Option<String>,
        current: String,
    },
    RolledBack {
        current: Option<String>,
        rejected: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivationSnapshot {
    pub schema_version: u16,
    pub generation: u64,
    pub phase: ActivationPhase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivationJournal {
    snapshot: ActivationSnapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryAction {
    DiscardCandidate,
    RestorePrevious,
    RunHealthCheck,
    CompleteRollback,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivationError {
    InvalidReleaseId,
    SameRelease,
    UnsupportedSchema,
    InvalidSnapshot,
    GenerationOverflow,
    InvalidTransition,
}

impl fmt::Display for ActivationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidReleaseId => "release identifier is invalid",
            Self::SameRelease => "candidate release is already active",
            Self::UnsupportedSchema => "activation journal schema is unsupported",
            Self::InvalidSnapshot => "activation journal snapshot is invalid",
            Self::GenerationOverflow => "activation journal generation overflowed",
            Self::InvalidTransition => "activation journal transition is invalid",
        };
        formatter.write_str(message)
    }
}

impl Error for ActivationError {}

impl ActivationJournal {
    /// Starts an activation transaction after a candidate has been staged and verified.
    pub fn prepare(previous: Option<&str>, candidate: &str) -> Result<Self, ActivationError> {
        validate_release_id(candidate)?;
        if let Some(previous) = previous {
            validate_release_id(previous)?;
            if previous == candidate {
                return Err(ActivationError::SameRelease);
            }
        }
        Ok(Self {
            snapshot: ActivationSnapshot {
                schema_version: JOURNAL_SCHEMA_VERSION,
                generation: 0,
                phase: ActivationPhase::Prepared {
                    previous: previous.map(str::to_owned),
                    candidate: candidate.to_owned(),
                },
            },
        })
    }

    /// Reconstructs a journal from host-persisted data, rejecting unknown or inconsistent state.
    pub fn restore(snapshot: ActivationSnapshot) -> Result<Self, ActivationError> {
        if snapshot.schema_version != JOURNAL_SCHEMA_VERSION {
            return Err(ActivationError::UnsupportedSchema);
        }
        validate_snapshot(&snapshot)?;
        Ok(Self { snapshot })
    }

    pub fn snapshot(&self) -> ActivationSnapshot {
        self.snapshot.clone()
    }

    pub const fn schema_version(&self) -> u16 {
        self.snapshot.schema_version
    }

    pub const fn generation(&self) -> u64 {
        self.snapshot.generation
    }

    pub fn phase(&self) -> &ActivationPhase {
        &self.snapshot.phase
    }

    /// Records intent before the host changes its active-release pointer.
    pub fn begin_switch(&mut self) -> Result<(), ActivationError> {
        let ActivationPhase::Prepared {
            previous,
            candidate,
        } = &self.snapshot.phase
        else {
            return Err(ActivationError::InvalidTransition);
        };
        self.transition(ActivationPhase::Switching {
            previous: previous.clone(),
            candidate: candidate.clone(),
        })
    }

    /// Records that the host switched to the candidate and made that change durable.
    pub fn confirm_switched(&mut self) -> Result<(), ActivationError> {
        let ActivationPhase::Switching {
            previous,
            candidate,
        } = &self.snapshot.phase
        else {
            return Err(ActivationError::InvalidTransition);
        };
        self.transition(ActivationPhase::AwaitingHealthCheck {
            previous: previous.clone(),
            candidate: candidate.clone(),
        })
    }

    /// Commits only after the host reports a successful health check.
    pub fn commit(&mut self) -> Result<(), ActivationError> {
        let ActivationPhase::AwaitingHealthCheck {
            previous,
            candidate,
        } = &self.snapshot.phase
        else {
            return Err(ActivationError::InvalidTransition);
        };
        self.transition(ActivationPhase::Committed {
            previous: previous.clone(),
            current: candidate.clone(),
        })
    }

    /// Records rollback intent before the host restores the previous active release.
    pub fn begin_rollback(&mut self) -> Result<(), ActivationError> {
        let ActivationPhase::AwaitingHealthCheck {
            previous,
            candidate,
        } = &self.snapshot.phase
        else {
            return Err(ActivationError::InvalidTransition);
        };
        self.transition(ActivationPhase::RollingBack {
            previous: previous.clone(),
            rejected: candidate.clone(),
        })
    }

    /// Persists rollback intent when startup finds an interrupted Switching phase.
    pub fn begin_recovery_rollback(&mut self) -> Result<(), ActivationError> {
        let ActivationPhase::Switching {
            previous,
            candidate,
        } = &self.snapshot.phase
        else {
            return Err(ActivationError::InvalidTransition);
        };
        self.transition(ActivationPhase::RollingBack {
            previous: previous.clone(),
            rejected: candidate.clone(),
        })
    }

    /// Completes the journal only after the host confirms restoration or deactivation.
    pub fn confirm_rollback(&mut self) -> Result<(), ActivationError> {
        let ActivationPhase::RollingBack { previous, rejected } = &self.snapshot.phase else {
            return Err(ActivationError::InvalidTransition);
        };
        self.transition(ActivationPhase::RolledBack {
            current: previous.clone(),
            rejected: rejected.clone(),
        })
    }

    /// Returns the idempotent host operation required after a process restart.
    pub const fn recovery_action(&self) -> RecoveryAction {
        match &self.snapshot.phase {
            ActivationPhase::Prepared { .. } => RecoveryAction::DiscardCandidate,
            ActivationPhase::Switching { .. } => RecoveryAction::RestorePrevious,
            ActivationPhase::AwaitingHealthCheck { .. } => RecoveryAction::RunHealthCheck,
            ActivationPhase::RollingBack { .. } => RecoveryAction::CompleteRollback,
            ActivationPhase::Committed { .. } | ActivationPhase::RolledBack { .. } => {
                RecoveryAction::None
            }
        }
    }

    fn transition(&mut self, phase: ActivationPhase) -> Result<(), ActivationError> {
        self.snapshot.generation = self
            .snapshot
            .generation
            .checked_add(1)
            .ok_or(ActivationError::GenerationOverflow)?;
        self.snapshot.phase = phase;
        Ok(())
    }
}

fn validate_snapshot(snapshot: &ActivationSnapshot) -> Result<(), ActivationError> {
    let (previous, current, valid_generation) = match &snapshot.phase {
        ActivationPhase::Prepared {
            previous,
            candidate,
        } => (
            previous.as_deref(),
            Some(candidate.as_str()),
            snapshot.generation == 0,
        ),
        ActivationPhase::Switching {
            previous,
            candidate,
        } => (
            previous.as_deref(),
            Some(candidate.as_str()),
            snapshot.generation == 1,
        ),
        ActivationPhase::AwaitingHealthCheck {
            previous,
            candidate,
        } => (
            previous.as_deref(),
            Some(candidate.as_str()),
            snapshot.generation == 2,
        ),
        ActivationPhase::RollingBack { previous, rejected } => (
            previous.as_deref(),
            Some(rejected.as_str()),
            matches!(snapshot.generation, 2 | 3),
        ),
        ActivationPhase::Committed { previous, current } => (
            previous.as_deref(),
            Some(current.as_str()),
            snapshot.generation == 3,
        ),
        ActivationPhase::RolledBack { current, rejected } => (
            current.as_deref(),
            Some(rejected.as_str()),
            matches!(snapshot.generation, 3 | 4),
        ),
    };
    if !valid_generation {
        return Err(ActivationError::InvalidSnapshot);
    }
    if let Some(id) = previous {
        validate_release_id(id)?;
    }
    if let Some(id) = current {
        validate_release_id(id)?;
    }
    if previous.is_some() && previous == current {
        return Err(ActivationError::InvalidSnapshot);
    }
    Ok(())
}

fn validate_release_id(value: &str) -> Result<(), ActivationError> {
    if value.is_empty()
        || value.len() > MAX_RELEASE_ID_LEN
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
    {
        return Err(ActivationError::InvalidReleaseId);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn successful_activation_preserves_previous_release() -> Result<(), ActivationError> {
        let mut journal = ActivationJournal::prepare(Some("release-1"), "release-2")?;
        journal.begin_switch()?;
        journal.confirm_switched()?;
        assert_eq!(journal.recovery_action(), RecoveryAction::RunHealthCheck);
        journal.commit()?;
        assert_eq!(
            journal.phase(),
            &ActivationPhase::Committed {
                previous: Some("release-1".to_owned()),
                current: "release-2".to_owned(),
            }
        );
        assert_eq!(journal.recovery_action(), RecoveryAction::None);
        assert_eq!(journal.generation(), 3);
        Ok(())
    }

    #[test]
    fn rejects_invalid_and_duplicate_release_ids() {
        assert_eq!(
            ActivationJournal::prepare(None, "../release"),
            Err(ActivationError::InvalidReleaseId)
        );
        assert_eq!(
            ActivationJournal::prepare(Some("release-1"), "release-1"),
            Err(ActivationError::SameRelease)
        );
    }

    #[test]
    fn rejects_out_of_order_transitions() -> Result<(), ActivationError> {
        let mut journal = ActivationJournal::prepare(Some("old"), "new")?;
        assert_eq!(
            journal.confirm_switched(),
            Err(ActivationError::InvalidTransition)
        );
        assert_eq!(journal.commit(), Err(ActivationError::InvalidTransition));
        Ok(())
    }

    #[test]
    fn recovery_actions_cover_interrupted_phases() -> Result<(), ActivationError> {
        let mut journal = ActivationJournal::prepare(Some("old"), "new")?;
        assert_eq!(journal.recovery_action(), RecoveryAction::DiscardCandidate);
        journal.begin_switch()?;
        assert_eq!(journal.recovery_action(), RecoveryAction::RestorePrevious);
        journal.confirm_switched()?;
        assert_eq!(journal.recovery_action(), RecoveryAction::RunHealthCheck);
        journal.begin_rollback()?;
        assert_eq!(journal.recovery_action(), RecoveryAction::CompleteRollback);
        journal.confirm_rollback()?;
        assert_eq!(journal.recovery_action(), RecoveryAction::None);
        Ok(())
    }

    #[test]
    fn rollback_restores_previous_release() -> Result<(), ActivationError> {
        let mut journal = ActivationJournal::prepare(Some("stable-1"), "stable-2")?;
        journal.begin_switch()?;
        journal.confirm_switched()?;
        journal.begin_rollback()?;
        journal.confirm_rollback()?;
        assert_eq!(
            journal.phase(),
            &ActivationPhase::RolledBack {
                current: Some("stable-1".to_owned()),
                rejected: "stable-2".to_owned(),
            }
        );
        Ok(())
    }

    #[test]
    fn first_install_can_roll_back_to_no_active_release() -> Result<(), ActivationError> {
        let mut journal = ActivationJournal::prepare(None, "first-release")?;
        journal.begin_switch()?;
        journal.confirm_switched()?;
        journal.begin_rollback()?;
        journal.confirm_rollback()?;
        assert_eq!(
            journal.phase(),
            &ActivationPhase::RolledBack {
                current: None,
                rejected: "first-release".to_owned(),
            }
        );
        Ok(())
    }

    #[test]
    fn snapshot_round_trips_and_rejects_inconsistent_generation() -> Result<(), ActivationError> {
        let mut journal = ActivationJournal::prepare(Some("old"), "new")?;
        journal.begin_switch()?;
        journal.confirm_switched()?;
        let restored = ActivationJournal::restore(journal.snapshot())?;
        assert_eq!(restored, journal);
        let mut invalid = restored.snapshot();
        invalid.generation = 99;
        assert_eq!(
            ActivationJournal::restore(invalid),
            Err(ActivationError::InvalidSnapshot)
        );
        Ok(())
    }

    #[test]
    fn rejects_unknown_journal_schema() -> Result<(), ActivationError> {
        let mut snapshot = ActivationJournal::prepare(None, "first")?.snapshot();
        snapshot.schema_version = 2;
        assert_eq!(
            ActivationJournal::restore(snapshot),
            Err(ActivationError::UnsupportedSchema)
        );
        Ok(())
    }
}
