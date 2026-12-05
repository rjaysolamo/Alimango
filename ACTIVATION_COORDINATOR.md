# Durable Activation Coordinator (M11)

M11 composes the M6 activation state machine with the M8 generation-aware
journal repository. It makes journal persistence part of each coordinator
transition instead of leaving callers to remember the storage call separately.

## Transaction ordering

1. Call `ActivationCoordinator::prepare` after the candidate is verified and
   staged. It persists generation 0 (`Prepared`) before returning.
2. Call `begin_switch`. It persists `Switching` before the host changes the
   active-release reference.
3. Switch to the candidate using the platform-approved mechanism and make the
   active reference durable.
4. Call `confirm_switched`. It persists `AwaitingHealthCheck`.
5. Run the host's bounded health check.
6. On success, call `commit` to persist `Committed`.
7. On failure, call `begin_rollback` to persist `RollingBack` before
   restoring the previous release (or deactivating a failed first install).
8. After restoration is durable, call `confirm_rollback` to persist
   `RolledBack`.

Every transition uses the current generation as the M8 compare-and-store
precondition. The coordinator updates its in-memory journal only after the
repository reports successful persistence. A failed write leaves the in-memory
state unchanged and returns an error.

## Crash recovery

After process restart, construct a `JournalRepository` over the host's
`JournalStore` adapter and call `ActivationCoordinator::restore`. The stored
snapshot is decoded and validated before a coordinator is returned. Use
`plan_startup_recovery` from M10 with a trusted observation of the active
release before executing any recovery operation.

## Host responsibilities

- Perform the platform operation only after the corresponding intent method
  returns successfully.
- Call confirmation methods only after the platform operation is durable.
- Serialize activation and recovery across processes and other writers.
- Implement `JournalStore::compare_and_store` with atomic generation checking
  and platform-documented durability.
- Keep the previous known-good release until commit and retention policy allow
  its removal.
- Use bounded health checks and idempotent platform operations.
- Stop activation on any coordinator or storage error; do not guess or retry a
  stale transition without reloading and reconciling state.

## Boundaries

M11 does not perform filesystem switching, package installation, health checks,
rollback, process locking, or durable storage itself. It does not make a host
adapter atomic or durable; those properties remain platform-specific and must
be demonstrated on the target device and storage system. Native Android and
iOS application binaries must still use their permitted distribution paths.
