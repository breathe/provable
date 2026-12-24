//! Readings of named resources (docs/design.md, Crates): each reads one, and changes none.
//!
//! - `audit`: what this machine can act as, against what a flake declares and what was used.
//! - `costs`: where checks' time and resources go, read from recorded runs.
//! - `earlier`: an earlier run of the same tree, read from a state folder's runs.
//! - `events`: test events read from a step's recorded event log.
//! - `keys`: how well checks' keys hold, read from rechecks and observed reads.
//! - `marks`: marked data planted where checks should not read, and scans of what a step
//!   left behind.
//! - `measured`: measurements of a step, read from its record and events and kept by key.
//! - `observer`: what the processes of a run's steps did, from an observer that is proven
//!   before it is believed.
//! - `reads`: what a check read of its inputs, kept to predict when a changed file was not read.
//! - `signal`: when runs signal failure and where their time goes, read from recorded runs.

pub mod audit;
pub mod costs;
pub mod earlier;
pub mod events;
pub mod keys;
pub mod marks;
pub mod measured;
pub mod observer;
pub mod reads;
pub mod signal;
