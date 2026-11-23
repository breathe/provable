//! The `provable` command's library: each subcommand as a function over its effects, so tests
//! run the same code as the binary.

pub mod check;
pub mod nix;

#[cfg(test)]
mod tests;
