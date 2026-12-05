# Source Architecture

ALIMANGO remains a single Rust crate. Source is grouped into domain modules
so each area owns its implementation without adding unnecessary crate
boundaries or dependencies.

## Module tree

```text
src/
├── lib.rs
├── activation/
│   ├── mod.rs
│   ├── coordinator.rs
│   ├── executor.rs
│   ├── recovery.rs
│   ├── recovery_executor.rs
│   └── startup.rs
├── package/
│   ├── mod.rs
│   ├── archive.rs
│   ├── downloader.rs
│   └── staging.rs
├── persistence/
│   ├── mod.rs
│   ├── journal.rs
│   └── journal_store.rs
└── release/
    ├── mod.rs
    ├── compatibility.rs
    ├── crypto.rs
    └── manifest.rs
```

## Responsibilities

- **activation** owns the activation state machine, durable transition
  coordinator, activation execution, recovery reconciliation and execution,
  and the fail-closed startup recovery entry point.
- **package** owns bounded package delivery, archive entry validation, secure extraction, and safe filesystem staging.
- **persistence** owns the bounded journal codec and generation-aware storage
  repository boundary.
- **release** owns manifest types, cryptographic authenticity/integrity
  verification, and compatibility policy.
- **update** composes release verification, compatibility, package delivery,
  and staging without performing extraction or platform activation.

## Dependency boundaries

- Release validation and cryptography do not perform package activation.
- Package delivery consumes release metadata and verification interfaces.
- Persistence serializes activation snapshots but does not perform host I/O.
- Activation orchestration composes persistence and recovery decisions.
- Update orchestration depends on release, package, and staging boundaries.
- Platform side effects remain the responsibility of host adapters.

## Public API compatibility

The original crate-root module paths remain available through re-exports,
including `alimango::manifest`, `alimango::coordinator`, and
`alimango::journal_store`. New code can also use domain paths such as
`alimango::release::manifest` and `alimango::activation::coordinator`.

This refactor changes source organization only. It does not change update
semantics, journal encoding, public types, platform boundaries, or runtime
behavior.
