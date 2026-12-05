# Startup Recovery Gate (M10)

M10 provides one fail-closed entry point for startup recovery. It composes the
M8 journal repository, M7 bounded decoder, and M9 recovery planner.

## Startup contract

Before serving the updated application, the host must:

1. Obtain the observed active release from a trusted platform-specific source.
2. Load the persisted journal through `JournalRepository`.
3. Call `plan_startup_recovery` with the repository and observed active release.
4. Execute only the returned plan using idempotent, platform-approved operations.
5. Keep the application unavailable if planning returns an error.

A missing journal is not treated as an implicit first install. The host must
distinguish a deliberately initialized installation from missing or lost state
through its own trusted installation metadata. Corrupt, oversized, unreadable,
unsupported, or inconsistent journal state is an error and must not be guessed.

## API

```rust
plan_startup_recovery(
    repository: &mut JournalRepository<S>,
    observed_active: Option<&str>,
) -> Result<RecoveryPlan, StartupRecoveryError<S::Error>>
```

The returned `RecoveryPlan` is the M9 plan. Errors distinguish a missing
journal, journal storage/codec failure, and active-release reconciliation
failure.

## Boundaries

M10 does not read platform state, perform file operations, switch releases,
run health checks, commit or roll back an activation, or provide a durable
storage adapter. The host remains responsible for trustworthy observations,
serialized startup, idempotent execution, platform durability, and permitted
application update mechanisms.

A successful plan is not proof that its host-side operation has completed.
The host must persist each required state transition in the M6/M8 order and
must not report recovery complete until its platform operation and journal
update are durable.
