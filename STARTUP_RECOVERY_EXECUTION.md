# Startup Recovery Execution (M13)

M13 executes validated M9 recovery plans through the M12 host boundary and
the M11 durable activation coordinator.

## Required startup sequence

1. Restore ActivationCoordinator from the persisted journal. Missing or invalid
   state remains a hard startup failure.
2. Provide an ActivationRecoveryHost with trusted active-release observation
   and bounded, idempotent operations.
3. Call execute_recovery before making the application available.
4. Keep the application unavailable if recovery returns an error.

## Recovery ordering

- Prepared: discard the staged candidate. The journal remains Prepared, so
  candidate discard must be idempotent.
- Switching: persist RollingBack before restoring the previous release.
  M13 accepts generation 2 for this recovery-only transition.
- AwaitingHealthCheck: run the bounded health check; commit on success or
  persist rollback intent before restoring on failure.
- RollingBack: repeat idempotent restoration and verify the active release
  before persisting RolledBack.
- Terminal phases: verify the observed active release and leave the journal
  unchanged.

Every restoration is followed by a fresh active-release observation. A
mismatch prevents journal confirmation. Host errors are ambiguous and are not
retried inside the same call; the next startup reconciles from the last durable
phase.

## Boundaries

M13 does not implement a platform adapter, candidate deletion, filesystem
switching, process locking, startup serialization, or storage durability. The
host must provide those guarantees. The caller must serialize startup recovery
against all activation and update operations.
