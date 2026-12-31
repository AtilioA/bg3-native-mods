//! Logic that needs neither Windows nor the game. Miri, Kani and Loom can run all of it.

#![forbid(unsafe_code)]

pub mod address;
pub mod handover;
pub mod lspk;
pub mod membership_table;
pub mod repack_queue;

// Loom compiles `handover` and `repack_queue` with its own `crate::sync`.
use std::sync;
