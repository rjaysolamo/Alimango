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

#![forbid(unsafe_code)]

pub mod activation;
pub mod compatibility;
pub mod coordinator;
pub mod crypto;
pub mod downloader;
pub mod journal;
pub mod journal_store;
pub mod manifest;
pub mod recovery;
pub mod staging;
pub mod startup;
