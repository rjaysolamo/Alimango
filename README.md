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

M1 introduces a typed release-manifest model with validation for:

- Application and release identifiers.
- Strict numeric MAJOR.MINOR.PATCH versions.
- Release channels, target platforms, and CPU architectures.
- HTTPS package locations, non-zero package sizes, and SHA-256 digest shape.
- Supported manifest schema version.

The current SHA-256 field is validated as metadata only. Package hashing, signature verification, wire-format parsing, and downloads are not implemented yet.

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
