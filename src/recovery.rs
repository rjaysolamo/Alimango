//! Reconciles persisted activation intent with the host's observed active release.
//!
//! Recovery plans are produced only when the host state is consistent with the
//! journal phase. This module never performs platform side effects.

use std::{error::Error, fmt};

use crate::activation::{ActivationJournal, ActivationPhase, ActivationSnapshot};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryPlan {
    DiscardCandidate {
        candidate: String,
        keep_active: Option<String>,
    },
    RestorePrevious {
        rejected: String,
        previous: Option<String>,
    },
    RunHealthCheck {
        candidate: String,
        previous: Option<String>,
    },
    CompleteRollback {
        rejected: String,
        previous: Option<String>,
    },
    KeepCommitted {
        current: String,
    },
    KeepRolledBack {
        current: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryError {
    InvalidSnapshot,
    ActiveReleaseMismatch,
}

impl fmt::Display for RecoveryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidSnapshot => "activation snapshot is invalid",
            Self::ActiveReleaseMismatch => {
                "host active release does not match activation journal"
            }
        })
    }
}

impl Error for RecoveryError {}

/// Produces a recovery plan only when observed host state matches journal intent.
///
/// For in-progress phases where the side effect may have happened immediately
/// before a crash, either the old or new release may be observed as documented
/// below. Any unrelated active release is rejected.
pub fn reconcile_recovery(
    snapshot: &ActivationSnapshot,
    observed_active: Option<&str>,
) -> Result<RecoveryPlan, RecoveryError> {
    ActivationJournal::restore(snapshot.clone()).map_err(|_| RecoveryError::InvalidSnapshot)?;

    match &snapshot.phase {
        ActivationPhase::Prepared {
            previous,
            candidate,
        } => {
            require_active(observed_active, previous.as_deref())?;
            Ok(RecoveryPlan::DiscardCandidate {
                candidate: candidate.clone(),
                keep_active: previous.clone(),
            })
        }
        ActivationPhase::Switching {
            previous,
            candidate,
        } => {
            require_either(observed_active, previous.as_deref(), Some(candidate))?;
            Ok(RecoveryPlan::RestorePrevious {
                rejected: candidate.clone(),
                previous: previous.clone(),
            })
        }
        ActivationPhase::AwaitingHealthCheck {
            previous,
            candidate,
        } => {
            require_active(observed_active, Some(candidate))?;
            Ok(RecoveryPlan::RunHealthCheck {
                candidate: candidate.clone(),
                previous: previous.clone(),
            })
        }
        ActivationPhase::RollingBack { previous, rejected } => {
            require_either(observed_active, previous.as_deref(), Some(rejected))?;
            Ok(RecoveryPlan::CompleteRollback {
                rejected: rejected.clone(),
                previous: previous.clone(),
            })
        }
        ActivationPhase::Committed { current, .. } => {
            require_active(observed_active, Some(current))?;
            Ok(RecoveryPlan::KeepCommitted {
                current: current.clone(),
            })
        }
        ActivationPhase::RolledBack { current, .. } => {
            require_active(observed_active, current.as_deref())?;
            Ok(RecoveryPlan::KeepRolledBack {
                current: current.clone(),
            })
        }
    }
}

fn require_active(
    observed: Option<&str>,
    expected: Option<&str>,
) -> Result<(), RecoveryError> {
    if observed == expected {
        Ok(())
    } else {
        Err(RecoveryError::ActiveReleaseMismatch)
    }
}

fn require_either(
    observed: Option<&str>,
    first: Option<&str>,
    second: Option<&str>,
) -> Result<(), RecoveryError> {
    if observed == first || observed == second {
        Ok(())
    } else {
        Err(RecoveryError::ActiveReleaseMismatch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activation::ActivationError;

    fn switching_snapshot() -> Result<ActivationSnapshot, ActivationError> {
        let mut journal = ActivationJournal::prepare(Some("release-1"), "release-2")?;
        journal.begin_switch()?;
        Ok(journal.snapshot())
    }

    fn awaiting_health_snapshot() -> Result<ActivationSnapshot, ActivationError> {
        let mut journal = ActivationJournal::prepare(Some("release-1"), "release-2")?;
        journal.begin_switch()?;
        journal.confirm_switched()?;
        Ok(journal.snapshot())
    }

    fn rolling_back_snapshot() -> Result<ActivationSnapshot, ActivationError> {
        let mut journal = awaiting_health_snapshot()
            .and_then(ActivationJournal::restore)?;
        journal.begin_rollback()?;
        Ok(journal.snapshot())
    }

    fn committed_snapshot() -> Result<ActivationSnapshot, ActivationError> {
        let mut journal = awaiting_health_snapshot()
            .and_then(ActivationJournal::restore)?;
        journal.commit()?;
        Ok(journal.snapshot())
    }

    fn rolled_back_snapshot() -> Result<ActivationSnapshot, ActivationError> {
        let mut journal = rolling_back_snapshot()
            .and_then(ActivationJournal::restore)?;
        journal.confirm_rollback()?;
        Ok(journal.snapshot())
    }

    #[test]
    fn prepared_requires_previous_release_to_remain_active() -> Result<(), Box<dyn Error>> {
        let journal = ActivationJournal::prepare(Some("release-1"), "release-2")?;
        assert_eq!(
            reconcile_recovery(&journal.snapshot(), Some("release-1"))?,
            RecoveryPlan::DiscardCandidate {
                candidate: "release-2".to_owned(),
                keep_active: Some("release-1".to_owned()),
            }
        );
        assert_eq!(
            reconcile_recovery(&journal.snapshot(), Some("unexpected")),
            Err(RecoveryError::ActiveReleaseMismatch)
        );
        Ok(())
    }

    #[test]
    fn switching_accepts_only_old_or_candidate_release() -> Result<(), Box<dyn Error>> {
        let snapshot = switching_snapshot()?;
        assert!(matches!(
            reconcile_recovery(&snapshot, Some("release-1")),
            Ok(RecoveryPlan::RestorePrevious { .. })
        ));
        assert!(matches!(
            reconcile_recovery(&snapshot, Some("release-2")),
            Ok(RecoveryPlan::RestorePrevious { .. })
        ));
        assert_eq!(
            reconcile_recovery(&snapshot, Some("unexpected")),
            Err(RecoveryError::ActiveReleaseMismatch)
        );
        Ok(())
    }

    #[test]
    fn health_check_requires_candidate_to_be_active() -> Result<(), Box<dyn Error>> {
        let snapshot = awaiting_health_snapshot()?;
        assert!(matches!(
            reconcile_recovery(&snapshot, Some("release-2")),
            Ok(RecoveryPlan::RunHealthCheck { .. })
        ));
        assert_eq!(
            reconcile_recovery(&snapshot, Some("release-1")),
            Err(RecoveryError::ActiveReleaseMismatch)
        );
        Ok(())
    }

    #[test]
    fn rollback_accepts_only_rejected_or_previous_release() -> Result<(), Box<dyn Error>> {
        let snapshot = rolling_back_snapshot()?;
        assert!(matches!(
            reconcile_recovery(&snapshot, Some("release-1")),
            Ok(RecoveryPlan::CompleteRollback { .. })
        ));
        assert!(matches!(
            reconcile_recovery(&snapshot, Some("release-2")),
            Ok(RecoveryPlan::CompleteRollback { .. })
        ));
        assert_eq!(
            reconcile_recovery(&snapshot, Some("unexpected")),
            Err(RecoveryError::ActiveReleaseMismatch)
        );
        Ok(())
    }

    #[test]
    fn terminal_phases_require_their_recorded_active_release() -> Result<(), Box<dyn Error>> {
        let committed = committed_snapshot()?;
        assert!(matches!(
            reconcile_recovery(&committed, Some("release-2")),
            Ok(RecoveryPlan::KeepCommitted { .. })
        ));
        assert_eq!(
            reconcile_recovery(&committed, Some("release-1")),
            Err(RecoveryError::ActiveReleaseMismatch)
        );

        let rolled_back = rolled_back_snapshot()?;
        assert!(matches!(
            reconcile_recovery(&rolled_back, Some("release-1")),
            Ok(RecoveryPlan::KeepRolledBack { .. })
        ));
        assert_eq!(
            reconcile_recovery(&rolled_back, Some("release-2")),
            Err(RecoveryError::ActiveReleaseMismatch)
        );
        Ok(())
    }

    #[test]
    fn first_install_recovery_handles_absent_active_release() -> Result<(), Box<dyn Error>> {
        let journal = ActivationJournal::prepare(None, "release-1")?;
        assert!(matches!(
            reconcile_recovery(&journal.snapshot(), None),
            Ok(RecoveryPlan::DiscardCandidate { .. })
        ));

        let mut switching = ActivationJournal::restore(journal.snapshot())?;
        switching.begin_switch()?;
        assert!(matches!(
            reconcile_recovery(&switching.snapshot(), Some("release-1")),
            Ok(RecoveryPlan::RestorePrevious { previous: None, .. })
        ));
        assert!(matches!(
            reconcile_recovery(&switching.snapshot(), None),
            Ok(RecoveryPlan::RestorePrevious { previous: None, .. })
        ));
        Ok(())
    }

    #[test]
    fn invalid_snapshot_fails_closed() {
        let snapshot = ActivationSnapshot {
            schema_version: 99,
            generation: 0,
            phase: crate::activation::ActivationPhase::Prepared {
                previous: None,
                candidate: "release-1".to_owned(),
            },
        };
        assert_eq!(
            reconcile_recovery(&snapshot, None),
            Err(RecoveryError::InvalidSnapshot)
        );
    }
}
