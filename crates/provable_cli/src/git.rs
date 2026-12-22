//! Git, as provable runs it.

use std::process::Command;

/// `git`, to be given a repository and what to do there. Every call of provable's starts
/// here.
pub fn command() -> Command {
    Command::new("git")
}
