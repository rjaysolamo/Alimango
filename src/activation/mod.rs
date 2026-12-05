//! Journaled activation state machine and crash-recovery decisions.
//!
//! Hosts persist snapshots before and after platform side effects. The core does
//! not claim that filesystem renames are atomic or durable on every operating system.

pub mod coordinator;
pub mod executor;
pub mod recovery;
pub mod startup;

use std::{error::Error, fmt};
