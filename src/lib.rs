//! ALIMANGO is a pure Rust application update engine.
//!
//! Release authenticity and package integrity are verified before update
//! delivery or activation is permitted. Platform-specific update behavior
//! remains the responsibility of compliant host adapters.

#![forbid(unsafe_code)]

pub mod crypto;
pub mod downloader;
pub mod manifest;
