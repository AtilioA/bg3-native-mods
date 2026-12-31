//! Logic that needs neither Windows nor the game. Miri, Kani and Loom can run all of it.

#![forbid(unsafe_code)]

pub mod batch;
pub mod cache;
pub mod calls;
pub mod docs;
pub mod locate;

// `batch` takes these from its parent, so that Loom can replace them.
use std::sync;
