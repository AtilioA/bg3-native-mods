//! Logic that needs neither Windows nor the game. Kani and Loom can run all of it.

#![forbid(unsafe_code)]

pub mod lsv;
pub mod names;
pub mod paths;
pub mod rel32;
pub mod search;
pub mod shared;
pub mod steps;
pub mod views;

// `shared` takes its atomics from here, so that Loom can put its own in their place.
use std::sync;
