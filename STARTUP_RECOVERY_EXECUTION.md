# Startup Recovery Execution (M13 / M14)

M13 executes validated recovery plans through the durable activation coordinator
and host boundary. M14 adds a single entry point that restores the coordinator
and completes recovery before the caller makes the application available.

## Required startup sequence

1. Create the host-provided journal repository.
2. Call \`recover_startup(repository, host)\`.
3. Keep the application unavailable if the call returns an error.
4. Use the returned coordinator only after recovery succeeds.

## Recovery ordering

- Prepared: discard the staged candidate. The journal remains Prepared, so
  candidate discard must be idempotent.
- Switching: persist RollingBack before restoring the previous release.
- AwaitingHealthCheck: run the bounded health check; commit on success or
  persist rollback intent before restoring on failure.
- RollingBack: repeat idempotent restoration and verify the active release
  before persisting RolledBack.
- Terminal phases: verify the observed active release and leave the journal
  unchanged.

Every activation and restoration is followed by a fresh active-release
observation before the journal confirms the side effect. A mismatch prevents
confirmation. Host errors are ambiguous and are not retried inside the same
call; the next startup reconciles from the last durable phase.

## Boundaries

The caller must serialize startup recovery against activation and update
operations. The host must provide trusted active-release observation, bounded
and idempotent operations, and the documented storage guarantees.

No platform adapter, filesystem switching, process locking, or cross-platform
durability guarantee is implemented by this milestone.
