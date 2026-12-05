# Recovery Reconciliation (M9)

M9 adds a pure Rust recovery planner that compares a validated M6 activation
snapshot with the host's observed active release. It returns a typed recovery
plan only when the observed state is consistent with the journal phase.

## Reconciliation rules

| Journal phase | Accepted observed active release | Recovery plan |
| --- | --- | --- |
| Prepared | Previous release (or none for first install) | DiscardCandidate |
| Switching | Previous or candidate release | RestorePrevious |
| AwaitingHealthCheck | Candidate release | RunHealthCheck |
| RollingBack | Previous or rejected release | CompleteRollback |
| Committed | Committed current release | KeepCommitted |
| RolledBack | Restored current release (or none for failed first install) | KeepRolledBack |

An unrelated active release, malformed snapshot, or unsupported schema returns
an error. The planner never selects a release based on guesswork.

## API

Call `reconcile_recovery(&snapshot, observed_active)` after loading and
validating the journal through `JournalRepository` and independently observing
the host's active-release identity.

The returned `RecoveryPlan` describes the idempotent host operation. The host
must execute it using platform-approved mechanisms and persist every journal
transition in the M6/M8 ordering contract. The planner performs no filesystem,
process, installation, health-check, or network operations.

## Security boundaries

The host must obtain `observed_active` from a trusted view of the actual
platform state, not from the journal itself or an untrusted cache. It must
serialize recovery with normal activation so both cannot mutate active state
concurrently. If reconciliation fails, stop activation and require explicit
host-specific recovery; do not overwrite the journal or activate a candidate.

M9 does not prove that the host's observation is truthful, execute recovery,
implement platform locking, or provide crash/power-loss durability. Those
remain responsibilities of the concrete host adapter.
