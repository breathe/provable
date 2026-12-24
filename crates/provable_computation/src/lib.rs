//! What running a check or a build needs, whoever asked for it: its confinement, the folders
//! it works in, and what is kept of what it says and uses (docs/design.md, Crates).
//!
//! Nothing here holds a credential, or depends on what does: a step that is run has only what
//! it declares.

pub mod cache;
pub mod command;
pub mod confine;
pub mod detached;
pub mod events;
pub mod said;
pub mod scratch;
pub mod stderr;
pub mod usage;

#[cfg(test)]
mod tests;
