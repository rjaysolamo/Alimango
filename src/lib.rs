//! ALIMANGO is a pure Rust application update engine.
//!
//! Release authenticity and package integrity are verified before update
//! delivery or activation is permitted. Platform-specific update behavior
//! remains the responsibility of compliant host adapters.
//!
//! # Update acceptance order
//!
//! Hosts should verify release authenticity, validate compatibility, download
//! and verify package bytes, then hand off to a platform-compliant installer.
//!
//! # Source organization
//!
//! Implementation is grouped by domain under dedicated module directories.
//! Root-level re-exports preserve the original public module paths.

#![forbid(unsafe_code)]

pub mod activation;
pub mod package;
pub mod persistence;
pub mod release;
pub mod update;

// Backward-compatible module paths for existing consumers.
pub use activation::{coordinator, recovery, startup};
pub use package::{archive, downloader, staging};
pub use persistence::{journal, journal_store};
pub use release::{compatibility, crypto, manifest};
