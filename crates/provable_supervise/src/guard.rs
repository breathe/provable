//! What stops a command when the provable that runs it was killed.
//!
//! A killed process runs no code of its own, so another one has to stop what it started. A
//! [`Guard`] is that process: it is started before the command, is told the command's
//! process group by the command itself before that becomes the program it is to run, and
//! waits for its standard input to end, which the end of provable brings about however it
//! comes. It then stops the group.
//!
//! It makes that prompt, and nothing depends on it. The command and the guard are both given
//! the locks held for the command (`provable_steps::held`), so were the guard killed too,
//! nobody else gets them until the command has ended by itself.
//!
//! What is done between a fork and the start of a program has no safe wrapper, so this
//! module holds `unsafe` code.
#![allow(unsafe_code)]

use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

/// What a guard is told once the command is known to have ended. No group has this number.
const OVER: i32 = 0;

/// Let the process `command` starts have the open files `files`, under the numbers they have
/// here. Every other file of this process is closed in it as usual.
pub fn lend(command: &mut Command, files: Vec<OwnedFd>) {
    let share = move || {
        for file in &files {
            rustix::io::fcntl_setfd(file, rustix::io::FdFlags::empty())?;
        }
        Ok(())
    };
    // SAFETY: between the fork and the exec this only makes system calls (`fcntl`), on files
    // the closure owns; it takes no lock and allocates nothing.
    unsafe { command.pre_exec(share) };
}

/// Have the process `command` starts lead a new session, and so a new process group.
pub(crate) fn apart(command: &mut Command) {
    let leave = || {
        rustix::process::setsid()?;
        Ok(())
    };
    // SAFETY: as in `lend`: one system call (`setsid`), and nothing allocated.
    unsafe { command.pre_exec(leave) };
}

/// The process beside a command that stops it when this one is killed.
pub struct Guard {
    process: Child,
    tell: PipeWriter,
    /// Kept open so that telling a guard that has ended is no error: it would end the command
    /// by a signal before it began.
    _hear: PipeReader,
}

impl Guard {
    /// Start `stops`, a command that calls [`left`] and stops what it is told, sharing `files`.
    pub fn start(mut stops: Command, files: Vec<OwnedFd>) -> io::Result<Guard> {
        let (hear, tell) = io::pipe()?;
        lend(&mut stops, files);
        let process = stops
            .stdin(hear.try_clone()?)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // What stops this process's group is not for the guard.
            .process_group(0)
            .spawn()?;
        Ok(Guard {
            process,
            tell,
            _hear: hear,
        })
    }

    /// Have the process `command` starts tell the guard its group, which it leads.
    pub fn told_by(&self, command: &mut Command) -> io::Result<()> {
        let tell = self.tell.try_clone()?;
        let say = move || {
            let group = rustix::process::getpid().as_raw_nonzero().get();
            rustix::io::write(&tell, &group.to_ne_bytes())?;
            Ok(())
        };
        // SAFETY: as in `lend`: two system calls (`getpid`, `write`), and nothing allocated.
        unsafe { command.pre_exec(say) };
        Ok(())
    }

    /// The command is no longer run by this process: `gone` says whether every process of it
    /// was seen to have ended, or nothing when that is not known. When it was, the guard has
    /// nothing to do; otherwise it stops what is left. Whether all of it has ended now.
    pub fn end(self, gone: Option<bool>) -> bool {
        let Guard {
            mut process, mut tell, ..
        } = self;
        if gone == Some(true) {
            let _ = tell.write_all(&OVER.to_ne_bytes());
        }
        drop(tell);
        match gone {
            Some(true) => {
                let _ = process.wait();
                true
            }
            // Its processes outlived a kill. The guard tries again, and is not waited for.
            Some(false) => false,
            None => process.wait().is_ok_and(|status| status.success()),
        }
    }
}

/// What a guard finds once its standard input has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Left {
    /// The command was seen to end: nothing is left to do.
    Nothing,
    /// Whoever ran the command is gone, and no process said that it became the command.
    Unsaid,
    /// Whoever ran the command is gone, and this is its process group.
    Group(i32),
}

/// Wait for `told`, a guard's standard input, to end, or to say that the command did.
pub fn left(told: impl Read) -> io::Result<Left> {
    let mut said = vec![];
    // A group and the word that it is over are all that is ever said.
    told.take(8).read_to_end(&mut said)?;
    let numbers: Vec<i32> = said
        .as_chunks()
        .0
        .iter()
        .map(|bytes| i32::from_ne_bytes(*bytes))
        .collect();
    Ok(match numbers.as_slice() {
        [] => Left::Unsaid,
        [.., OVER] => Left::Nothing,
        [group, ..] => Left::Group(*group),
    })
}
