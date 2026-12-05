# Bounded Activation Execution (M12)

M12 adds a pure Rust execution boundary that coordinates the existing durable
activation journal with a host-provided implementation of `ActivationHost`.

## Execution contract

1. The coordinator must already contain a persisted `Prepared` snapshot.
2. The executor asks the host for its trusted active-release observation and
   requires it to match the previous release recorded in the prepared state.
3. It persists `Switching` before calling the host's activation operation.
4. It persists `AwaitingHealthCheck` only after the host reports activation
   complete and durable according to its platform contract.
5. A successful bounded health check permits the executor to persist
   `Committed`.
6. A failed health check causes it to persist `RollingBack`, ask the host to
   restore the previous release (or deactivate a failed first install), then
   persist `RolledBack`.

## Failure and recovery behavior

- An unexpected active release is rejected before switch intent is persisted.
- A host activation error leaves the journal in `Switching`. The error may be
  ambiguous about whether the host side effect occurred; startup recovery must
  reconcile observed state before another operation.
- A health-check error leaves `AwaitingHealthCheck` persisted. Startup recovery
  can safely re-evaluate the candidate rather than guessing its health.
- A restore error leaves `RollingBack` persisted for startup recovery.
- A journal persistence error stops execution immediately. The executor never
  assumes that an unconfirmed transition was stored.
- The executor does not automatically retry host operations.

## Host adapter requirements

Implementations must provide trusted active-release observation, idempotent
activation and restoration, finite operation timeouts, and bounded health
checks. A host must serialize activation and recovery across processes. It must
also implement the existing `JournalStore` contract with the platform's
documented atomic compare-and-store and durability guarantees.

M12 provides no native platform adapter, filesystem switch implementation,
process lock, or cross-platform atomicity guarantee. Those remain host
responsibilities and require target-platform testing.
