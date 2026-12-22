//! Pikko Music core: a small SQLite library index, local rule-based mixes
//! (no model) and a play queue. Pure logic, no GTK, no network.
#![allow(
    clippy::collapsible_if,
    clippy::needless_range_loop,
    clippy::type_complexity
)]

pub mod library;
pub mod mixes;
pub mod queue;

pub use library::{Library, ScanProgress, ScanReport, Track};
pub use mixes::{Mix, build_mix};
pub use queue::{Queue, Repeat};

#[cfg(feature = "engine")]
pub mod engine;
#[cfg(feature = "bus")]
pub mod mpris;
#[cfg(feature = "bus")]
pub mod music1;
pub mod names;
#[cfg(feature = "engine")]
pub mod offline;
#[cfg(feature = "engine")]
pub mod source;
