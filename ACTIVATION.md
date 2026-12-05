# Activation Host Contract (M6)

ALIMANGO M6 defines a platform-independent activation journal. It does not
perform native application replacement, filesystem pointer switching, health
checks, or durable storage itself. A host adapter is responsible for those
operations and must obey this ordering.

## Preconditions

Before creating an activation transaction, the host must:

1. Verify the signed release manifest and package digest (M2).
2. Validate application, platform, architecture, channel, and version compatibility (M4).
3. Stage verified regular-file contents within the M5 limits.
4. Keep the currently active release intact until the candidate passes health checks.

Release identifiers stored in the journal are opaque host identifiers restricted
to ASCII letters, digits, dot, underscore, and hyphen.

## Required transaction ordering

1. Create an M6 journal in `Prepared` and durably persist its snapshot.
2. Call `begin_switch`; durably persist the `Switching` snapshot **before**
   changing the host's active-release reference.
3. Switch to the candidate using the platform's supported mechanism. The host
   must preserve the previous release and make the active-reference change
   durable before calling `confirm_switched`.
4. Durably persist the `AwaitingHealthCheck` snapshot.
5. Run a bounded, host-defined health check. Commit only after it succeeds.
6. If the check fails, persist `RollingBack` before restoring the previous
   release (or deactivating a failed first install). Call `confirm_rollback`
   only after the host confirms that restoration is durable.

Persist every returned snapshot atomically using a host-appropriate journal
replacement strategy. Serialize the complete snapshot, including schema
version, generation, and phase. Reject unknown schema versions, invalid
identifiers, inconsistent generations, and malformed state. Use generation
checks or equivalent serialization to prevent concurrent writers from
overwriting newer journal state.

## Startup recovery

Read and validate the journal before serving the updated application. Execute
the idempotent host operation selected by `recovery_action`:

| Journal phase | Recovery action | Host responsibility |
| --- | --- | --- |
| Prepared | DiscardCandidate | Remove the unused candidate; keep previous active release |
| Switching | RestorePrevious | Ensure previous release is active; if this was a first install, ensure no candidate is active |
| AwaitingHealthCheck | RunHealthCheck | Re-run a bounded health check; commit on success or begin rollback on failure |
| RollingBack | CompleteRollback | Idempotently restore previous release or deactivate a failed first install, then confirm rollback |
| Committed | None | Keep current release; retain previous release according to host retention policy |
| RolledBack | None | Keep the restored state; rejected release remains inactive |

If the journal is missing, corrupt, unsupported, or cannot be reconciled with
the host's active-release state, fail closed and require host-specific recovery.
Never guess which release is safe to activate.

## Platform and durability requirements

- Use only platform-approved update mechanisms. Android/iOS native application
  binaries must still be updated through their permitted distribution paths.
- Do not assume a directory rename, symlink replacement, or file move is atomic
  or durable across filesystems, operating systems, or power loss.
- Keep active and candidate releases on the same supported storage domain when
  the platform's atomic-switch primitive requires it.
- Flush journal data and required parent-directory metadata using the platform's
  documented durability procedure before acknowledging a transition.
- Make switch, restore, discard, and health-check operations idempotent.
- Keep the previous known-good release until commit and the host's retention
  policy permit its removal.
- Apply timeouts to health checks and recovery operations. A hung check must
  not leave an unbounded activation transaction.
- Do not activate unverified, incompatible, partially staged, or journal-
  inconsistent content.

M6 supplies the state machine and recovery decisions only. A concrete durable
journal store, platform-specific atomic switch, health-check runner, and
end-to-end power-loss testing remain host-adapter responsibilities.
