# Update Pipeline

M15 provides one ordered, fail-closed entry point for preparing a release.

## Acceptance order

1. Verify the manifest signature against the explicitly provisioned trusted keyring.
2. Validate application, target, channel, package format, and strictly newer version.
3. Download the package through the caller-provided HTTPS transport.
4. Verify the downloaded package size and SHA-256 digest.
5. Copy the verified payload into a bounded private staging directory.
6. Re-open and verify the staged bytes before returning the prepared update.

Any failed stage returns a typed error. Signature or compatibility rejection happens before the transport is called. A staging error drops the unpersisted staging area. The caller-owned scratch download file is not deleted by the pipeline; the caller is responsible for its lifecycle.

## Host responsibilities

The `HttpsTransport` implementation must validate certificate chains and hostnames, reject HTTPS downgrade redirects, and enforce finite connection and read timeouts. The caller must provide a fresh, readable/writable scratch file and a staging parent directory suitable for private staging.

`PreparedUpdate` transfers ownership of the completed staging directory to the caller. The caller must retain it until the platform-approved installer and any required recovery operation have completed, then remove it.

## Explicit non-goals

M15 does not parse ZIP or TAR archives, extract archive entries, activate a release, roll back an installed release, or replace native Android/iOS application binaries. It does not bypass operating-system or app-store distribution policies. Those responsibilities remain with separately reviewed, platform-compliant host adapters and later milestones.
