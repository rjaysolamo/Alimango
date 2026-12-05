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

## Development status

ALIMANGO is at its initial repository-bootstrap stage. APIs and package formats are not yet stable.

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
