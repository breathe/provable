//! Readings of named resources (docs/design.md, Crates): each reads one, and changes none.
//!
//! - `marks`: marked data planted where checks should not read, and scans of what a step
//!   left behind.
//! - `observer`: what the processes of a run's steps did, from an observer that is proven
//!   before it is believed.

pub mod marks;
pub mod observer;
