//! The `provable` command's library: each subcommand as a function over its effects, so tests
//! run the same code as the binary.

// What running a step needs is a crate of its own, and is named here as the rest is.
pub use provable_computation::{cache, command, confine, detached, events, said, scratch, stderr, usage};

// First, so that every module after it prints by its macros.
#[macro_use]
pub mod print;

pub mod admit;
pub mod answer;
pub mod ask;
pub mod asked;
pub mod attempt;
pub mod audit;
pub mod authorities;
pub mod brought;
pub mod build;
pub mod change;
pub mod channel;
pub mod check;
pub mod claims;
pub mod collect;
pub mod converge;
pub mod costs;
pub mod crates;
pub mod deploy;
pub mod due;
pub mod earlier;
pub mod evidence;
pub mod gate;
pub mod git;
pub mod given;
pub mod help;
pub mod hint;
pub mod hold;
pub mod holds;
pub mod hook;
pub mod inline_tests;
pub mod inputs;
pub mod keys;
pub mod landed;
pub mod machine;
pub mod marks;
pub mod measured;
pub mod nix;
pub mod objects;
pub mod offered;
pub mod old_runs;
pub mod order;
pub mod outstanding;
pub mod passes;
pub mod prepared;
pub mod project;
pub mod publish;
pub mod reach;
pub mod reads;
pub mod recheck;
pub mod red;
pub mod root;
pub mod roots;
pub mod run;
pub mod sample;
pub mod schedule;
pub mod shared;
pub mod shell;
pub mod signal;
pub mod status;
pub mod step;
pub mod subject;
pub mod take;
pub mod tree;
pub mod turn;

#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;
