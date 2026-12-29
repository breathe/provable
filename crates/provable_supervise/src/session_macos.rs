//! The session each command is started in, which is its own.
//!
//! A session of its own has no terminal. A command left in the caller's session has the
//! caller's terminal, in a process group that is not the terminal's foreground one: whatever
//! in it sets the terminal, or reads from it, is suspended by the system, which nothing would
//! ever resume. The same command would run to its end where the caller had no terminal.
#![allow(unsafe_code)]

use crate::usage::Meter;
use rustix::process::{Pid, WaitId, WaitIdOptions, waitid};
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus};
use std::time::Duration;

/// A command that was started, and its exit once it has one.
pub struct Session {
    pub(crate) child: Child,
    pub(crate) leader: i32,
    status: Option<ExitStatus>,
}

impl Session {
    pub(crate) fn of(child: Child, leader: i32) -> Session {
        Session {
            child,
            leader,
            status: None,
        }
    }

    /// Start `command` as the leader of a new session, and so of a new process group.
    pub fn start(command: &mut Command) -> io::Result<Session> {
        let leave = || {
            rustix::process::setsid()?;
            Ok(())
        };
        // SAFETY: between the fork and the exec this makes one system call (`setsid`); it
        // takes no lock and allocates nothing.
        unsafe { command.pre_exec(leave) };
        let child = command.spawn()?;
        let leader = i32::try_from(child.id()).expect("a process id fits an i32");
        Ok(Session::of(child, leader))
    }

    /// The number of the session, of the process group and of the process that leads both.
    pub fn leader(&self) -> i32 {
        self.leader
    }

    /// The process all of the command descends from: the command itself.
    pub fn root(&self) -> i32 {
        self.leader
    }

    /// Whether the command has exited. What it used is read before it is reaped: the system
    /// holds that for an ended process until then.
    pub fn ended(&mut self, meter: &mut Meter) -> io::Result<bool> {
        if self.status.is_some() {
            return Ok(true);
        }
        let leader = Pid::from_raw(self.leader).expect("a process id is positive");
        let ended = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | WaitIdOptions::NOHANG;
        match waitid(WaitId::Pid(leader), ended) {
            // It may end from here on: then it is read, and reaped, at the next look.
            Ok(None) => return Ok(false),
            Ok(Some(_)) => {
                meter.follower.wait(Duration::ZERO);
                meter.last_of_root();
            }
            Err(_) => {}
        }
        self.status = self.child.try_wait()?;
        Ok(self.status.is_some())
    }

    /// The command's exit, once it has ended.
    pub fn status(&self) -> Option<ExitStatus> {
        self.status
    }

    /// Nothing more is asked of the command. Whether what was said of it is all there was.
    pub fn close(self, _meter: &mut Meter) -> bool {
        true
    }
}
