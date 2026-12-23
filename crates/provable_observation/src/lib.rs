//! Readings of named resources (docs/design.md, Crates): each reads one, and changes none.
//!
//! - `observer`: what the processes of a run's steps did, from an observer that is proven
//!   before it is believed.

pub mod observer;
