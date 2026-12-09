# ALIMANGO

**A pure Rust application update engine for secure, reliable, platform-compliant updates.**

ALIMANGO is designed to provide reusable update infrastructure for Rust-powered applications, starting with SUKI.

Its goal is to make compatible application updates safer and less disruptive through signed release metadata, integrity verification, controlled delivery, staged activation, and rollback.

> **Platform boundary:** ALIMANGO does not bypass operating-system or app-store policies. A Rust library cannot silently replace an installed native Android or iOS application binary. Native application updates must use the distribution mechanisms permitted by the target platform. ALIMANGO's OTA capabilities will be limited to content and runtime components that the host platform explicitly supports.

## Project principles

- Pure Rust implementation.
- Security-first, fail-closed behavior.
- Cryptographic authenticity and integrity verification.
- Explicit compatibility checks before activation.
- Atomic state transitions where the platform permits them.
- Recovery from interrupted downloads and failed activations.
- No secrets in logs or error messages.
- Small, testable components and minimal dependencies.

## Planned capabilities

The following are design goals, not claims about functionality already implemented:

1. Release manifests and version metadata.
2. Signature verification and package integrity checks.
3. Secure, resumable package delivery.
4. Platform and application compatibility validation.
5. Safe staging, activation, and rollback.
6. Integration interfaces for supported host applications.

## Current implementation

### M1 — Validated release manifest

M1 provides typed application/release identifiers, strict numeric versions, release channels, platform and architecture targets, HTTPS package locations, package metadata, SHA-256 digest shape validation, and schema-version validation.

### M2 — Cryptographic verification

M2 adds:

- Ed25519 verification of release manifests against an explicit trusted-key registry.
- A deterministic binary signing representation with the domain prefix `ALIMANGO-MANIFEST-V1\0`.
- SHA-256 package verification using bounded-memory streaming reads.
- Key identifier validation, duplicate-key rejection, and explicit key removal for revocation/rotation workflows.
- Tests covering deterministic encoding, signature tampering, unknown/revoked keys, duplicate keys, package truncation, size mismatch, and digest mismatch.

The signing format includes every M1 manifest field. Changing any signed field invalidates the signature. The signature envelope's key ID selects a trusted key; it does not replace trust provisioning. Applications must provision trusted public keys through a secure channel. M2 does not implement key distribution, remote key rotation, network downloads, package extraction, activation, or rollback.

### M3 — Secure package delivery

M3 adds a bounded streaming downloader over a strict HTTPS transport interface. It validates response status, declared length, range offsets, and strong ETag consistency; retries interrupted transfers; resumes only when the remote representation is pinned by a strong ETag; and verifies completed package size and SHA-256 before accepting it. Invalid package bytes are removed from the destination file.

The transport interface does not implement TLS itself. Host adapters must enforce certificate-chain and hostname verification, HTTPS-only redirects, and finite connection/read timeouts. A concrete network adapter and package extraction are outside this milestone.

### M4 — Platform and application compatibility

M4 adds a fail-closed compatibility policy that checks the manifest's application identifier, exact platform/architecture target, release channel, supported package format, and strictly newer version against host-provided installation constraints. Compatibility is a separate gate from signature verification: callers must verify authenticity before trusting a manifest, then validate compatibility before downloading or activating it. The host supplies its accepted package formats and current installation state. M4 does not infer OS API-level compatibility or claim that a package can replace a native application binary; platform-approved installation remains the host's responsibility.

### M5 — Safe package staging

M5 adds a bounded filesystem staging boundary for already-verified package contents. It creates a uniquely named private staging directory, accepts only normalized relative paths, rejects traversal and symlinked parent components, creates files exclusively (never overwriting existing entries), enforces per-file, total-byte, and file-count limits, syncs completed files, removes partial files after write failures, and cleans unpersisted staging directories on drop. The caller must explicitly persist a completed staging directory.

M5 intentionally does not parse ZIP/TAR archives, follow archive links, activate a release, replace native application binaries, or implement rollback. Archive adapters must validate entry types and metadata and route regular-file contents through this bounded staging API. Platform-specific activation is a later milestone.


### M6 — Journaled activation and rollback

M6 adds a versioned activation journal state machine with validated, persistable
snapshots; monotonic generation numbers; ordered switch, health-check, commit,
and rollback transitions; and explicit startup recovery decisions. It preserves
the previous release in committed state and supports rolling back a failed first
install to no active release. Tests cover transition ordering, snapshot restore,
invalid journal state, recovery decisions, successful activation, and rollback.

The platform adapter must durably persist each snapshot before/after its
corresponding side effect, implement idempotent platform-approved switching and
restoration, run bounded health checks, and preserve the previous release until
commit. M6 does not claim cross-platform filesystem atomicity or implement a
concrete durable journal store or native application installer. See
[ACTIVATION.md](ACTIVATION.md) for the required host contract and recovery rules.


### M7 — Bounded journal serialization

M7 adds a deterministic, dependency-free binary codec for M6 activation
snapshots. Encoding and decoding validate the journal state, enforce a 512-byte
maximum payload, and reject unknown tags, unsupported schemas, malformed
identifiers, truncated data, and trailing bytes. Tests cover round trips across
all activation phases and malformed-input rejection.

M7 does not write files or claim durable storage. Hosts remain responsible for
protected storage, serialized writers, platform-specific flush/replacement
semantics, and fail-closed recovery. See [JOURNAL_STORAGE.md](JOURNAL_STORAGE.md).


### M8 — Generation-aware journal storage boundary

M8 adds a host-implemented `JournalStore` contract and a repository that
bounds journal reads to 512 bytes, validates all loaded data with the M7 codec,
and accepts only generation 0 for initial creation or the exact next
generation for updates. Writes delegate to a host compare-and-store operation
that must atomically reject stale writers and confirm platform-documented
durability before returning success.

M8 does not implement filesystem persistence, locking, atomic replacement,
authenticated storage, or power-loss guarantees. Hosts must provide and test
those platform-specific guarantees. See [JOURNAL_STORE.md](JOURNAL_STORE.md).


### M9 — Fail-closed recovery state reconciliation

M9 adds a typed recovery planner that compares a validated activation snapshot
with the host's observed active release. It accepts only phase-appropriate
states, produces an explicit recovery plan, and rejects unexpected active
releases or invalid snapshots. It does not execute platform operations or claim
that host observations are trustworthy by themselves. See
[RECOVERY.md](RECOVERY.md).


### M10 — Fail-closed startup recovery gate

M10 adds a startup recovery entry point that loads the persisted journal through
the M8 repository, validates it with the M7 codec, and reconciles it with the
host's observed active release using the M9 planner. Missing, corrupt, oversized,
unreadable, or inconsistent state returns an explicit error; callers must not
start the updated application or guess which release is safe. The gate produces
a plan only and performs no platform side effects. See
[STARTUP_RECOVERY.md](STARTUP_RECOVERY.md).


### M11 — Durable activation coordinator

M11 adds an activation coordinator that composes the M6 state machine with the
M8 generation-aware journal repository. It persists the initial Prepared state
and every subsequent transition before exposing the new in-memory phase. The
host performs the associated platform operation between intent and confirmation
calls. Failed persistence leaves the coordinator's in-memory journal unchanged.
The coordinator does not execute platform operations or claim storage durability
beyond the host adapter's contract. See [ACTIVATION_COORDINATOR.md](ACTIVATION_COORDINATOR.md).


## Development

Install a current stable Rust toolchain with Cargo.

Run the repository checks:

```sh
cargo fmt --all -- --check
cargo check --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

## Security

Do not use ALIMANGO for production updates until the relevant verification, compatibility, activation, and recovery paths have been implemented, reviewed, and tested.

Please report suspected vulnerabilities privately rather than publishing exploit details in a public issue. A dedicated security reporting policy will be added before production use.

## License

No license has been selected yet. Until one is added, do not assume that the repository grants permission to use, modify, or redistribute its contents.


## Source architecture

The Rust implementation is organized by domain. See [ARCHITECTURE.md](ARCHITECTURE.md) for the module tree, responsibilities, and dependency boundaries.


### M12 — Bounded activation execution

M12 adds a pure Rust `ActivationHost` interface and executor that enforce the
durable journal ordering around host activation, bounded health checks, and
rollback. The executor verifies the observed active release before persisting
switch intent. Host-operation failures leave the last persisted phase available
for startup recovery; uncertain operations are never blindly retried. M12 does
not implement a native adapter, filesystem switching, process locking, or
cross-platform durability. See [ACTIVATION_EXECUTION.md](ACTIVATION_EXECUTION.md).


### M13 — Startup recovery execution

M13 executes validated startup recovery plans through the durable coordinator
and host boundary. It persists rollback intent before restoration, verifies the
observed active release before confirming rollback, and keeps terminal states
unchanged. Candidate discard is an idempotent host operation. See
[STARTUP_RECOVERY_EXECUTION.md](STARTUP_RECOVERY_EXECUTION.md).


### M14 — Startup and activation integration hardening

M14 adds a single startup entry point that restores the durable coordinator,
executes recovery, and returns the recovered coordinator only on success.
Activation and rollback operations now re-observe the host's active release
before confirming the corresponding journal transition. Unexpected results
leave the last durable in-progress phase available for recovery. See
[STARTUP_RECOVERY_EXECUTION.md](STARTUP_RECOVERY_EXECUTION.md).

### M15 — Transactional update preparation

M15 composes manifest signature verification, compatibility validation,
bounded HTTPS package delivery, and private package staging into one ordered
pipeline. The staged bytes are verified again before a `PreparedUpdate` is
returned. Authentication and compatibility failures occur before network
access, and unpersisted staging directories are cleaned on failure. M15 stops
at staging: archive extraction, activation, rollback, and native application
replacement remain outside this milestone. See [UPDATE_PIPELINE.md](UPDATE_PIPELINE.md).


### M16 — Secure package extraction

M16 adds a format-adapter boundary for extracting archive entries into a new
private staging directory. It validates every entry path, accepts regular
files and zero-length directory metadata only, rejects symbolic links, hard
links, and special files, and checks declared and actual uncompressed sizes.
Entry-count, per-entry, and aggregate uncompressed-byte limits are enforced;
any parser, metadata, or staging failure drops the incomplete staging area.

M16 does not include a ZIP/TAR parser. A format-specific adapter must parse
archive framing, classify entry types correctly, and surface malformed input
as an I/O error. The extraction boundary independently enforces output limits
and never follows archive links. See [PACKAGE_EXTRACTION.md](PACKAGE_EXTRACTION.md).
