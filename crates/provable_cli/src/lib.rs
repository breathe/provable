//! The `provable` command's library: each subcommand as a function over its effects, so tests
//! run the same code as the binary.

pub mod admit;
pub mod answer;
pub mod ask;
pub mod audit;
pub mod authorities;
pub mod brought;
pub mod build;
pub mod cache;
pub mod change;
pub mod channel;
pub mod check;
pub mod claims;
pub mod collect;
pub mod confine;
pub mod costs;
pub mod deploy;
pub mod detached;
pub mod due;
pub mod earlier;
pub mod events;
pub mod evidence;
pub mod gate;
pub mod git;
pub mod help;
pub mod hint;
pub mod hold;
pub mod holds;
pub mod hook;
pub mod inline_tests;
pub mod keys;
pub mod landed;
pub mod machine;
pub mod marks;
pub mod measured;
pub mod nix;
pub mod objects;
pub mod offered;
pub mod old_runs;
pub mod outstanding;
pub mod passes;
pub mod project;
pub mod reach;
pub mod reads;
pub mod recheck;
pub mod red;
pub mod root;
pub mod roots;
pub mod run;
pub mod sample;
pub mod schedule;
pub mod scratch;
pub mod shared;
pub mod shell;
pub mod signal;
pub mod status;
pub mod stderr;
pub mod subject;
pub mod take;
pub mod tree;
pub mod turn;
pub mod usage;

#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;
