//! Git, as provable runs it.

use std::process::Command;

/// `git`, to be given a repository and what to do there. Every call of provable's starts
/// here. It runs no program the repository names for itself: not its hooks, one of which may
/// call provable and so start a landing inside a landing, and not a file system monitor.
/// How a remote is reached and who signs in there stay the user's own settings.
pub fn command() -> Command {
    let mut command = Command::new("git");
    command.args(["-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false"]);
    command
}
