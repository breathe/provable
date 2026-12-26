//! The session each command is started in, which is its own.
//!
//! A session of its own has no terminal. A command left in the caller's session has the
//! caller's terminal, in a process group that is not the terminal's foreground one: whatever
//! in it sets the terminal, or reads from it, is suspended by the system, which nothing would
//! ever resume. The same command would run to its end where the caller had no terminal.

use std::collections::BTreeSet;
use std::io;
use std::process::{Child, Command};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The sessions of the commands this process is running, by the number of their leader.
static RUNNING: Mutex<BTreeSet<i32>> = Mutex::new(BTreeSet::new());

fn running() -> MutexGuard<'static, BTreeSet<i32>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The session of a command that is being run, until this is dropped.
pub struct Session(i32);

impl Session {
    /// Start `command` as the leader of a new session, and so of a new process group.
    pub fn start(command: &mut Command) -> io::Result<(Child, Session)> {
        crate::guard::apart(command);
        // Held over the start, so that no one sees the new process and not that it is a
        // command's: see `is_a_commands`.
        let mut running = running();
        let child = command.spawn()?;
        let leader = i32::try_from(child.id()).expect("a process id fits an i32");
        running.insert(leader);
        Ok((child, Session(leader)))
    }

    /// The number of the session, of the process group and of the process that leads both.
    pub fn leader(&self) -> i32 {
        self.0
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        running().remove(&self.0);
    }
}

/// Whether `session` is that of a command this process is running, whose processes are then
/// waited for by the thread that runs it and by no other.
#[cfg(not(target_os = "macos"))]
pub fn is_a_commands(session: i32) -> bool {
    running().contains(&session)
}
