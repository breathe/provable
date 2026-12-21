//! The logic of observing what a run's processes do, the same on every system
//! (docs/design.md, An observer of what a step's processes do). It holds no privilege and
//! reads no kernel: a collector does, one for each system, and hands on what it read.
//!
//! - `record`: a record as a collector's programs in the kernel send it.
//! - `path`: a path from what a record holds.
//! - `line`: the lines written, one JSON object each.
//! - `watch`: one watched run, from records to lines.
//! - `usage`: what the tree uses, from counts of time and energy to lines.
//! - `ask`: a run's side: it asks the machine's collector to watch, and writes what the
//!   collector answers to the run's file.
//! - `run`: a run's side too: an observer proven before it is believed, its lease, and each
//!   step's part of what it wrote. It reads the lines back, which takes a parser: it is
//!   built with the feature `run`, which a collector goes without, so that the program with
//!   the privilege holds none of it.

pub mod ask;
pub mod line;
pub mod path;
pub mod record;
#[cfg(feature = "run")]
pub mod run;
pub mod usage;
pub mod watch;

/// The name a collector of provable's gives for itself.
pub const NAME: &str = "provable-collector";

/// Where the machine's collector listens.
pub const SOCKET: &str = "/run/provable-collector/collector.sock";

/// Milliseconds since 1970, now.
pub fn now_ms() -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    i64::try_from(now.as_millis()).unwrap_or(i64::MAX)
}
