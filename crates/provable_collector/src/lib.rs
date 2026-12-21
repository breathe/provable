//! The collector: the one part of observing a run that holds a privilege (docs/design.md, An
//! observer of what a step's processes do). It reads the kernel for one process tree and
//! writes what the tree's processes did to whoever asked, a line for each thing. It observes
//! and never controls: it starts no process and changes nothing it watches. What it could
//! not see it says.
//!
//! - `kernel`: the programs, loaded and attached.
//! - `energy`: the energy counters the processor has.
//! - `instance`: one collector at a time.
//! - `serve`: the daemon, which answers one asker at a time on a socket.
//!
//! What a record means, and the lines, are `provable_observe`'s.

#[cfg(target_os = "linux")]
pub mod energy;
#[cfg(target_os = "linux")]
pub mod instance;
#[cfg(target_os = "linux")]
pub mod kernel;
#[cfg(target_os = "linux")]
pub mod serve;
