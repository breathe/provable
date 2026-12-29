//! The session each command is started in, and the process that holds it.
//!
//! The command leads a session of its own, which has no terminal: one left in the caller's
//! session is suspended by the system when it sets the caller's terminal or reads from it.
//!
//! Between provable and the command is a holder, a process of provable's own that does
//! nothing but wait. The kernel makes it the parent of every process below it whose own
//! parent has gone, whatever group or session that is in, so all that the command started
//! descends from the holder until it ends. The holder ends when nothing below it is left:
//! that is how the command is known to be gone, and what every process used is then in the
//! holder's count. It needs no privilege and no control group, which a session over SSH, for
//! one, may not make.
//!
//! The holder keeps what the command was given, its locks too, so they stay held for a
//! process that closed its own copy. It goes on when provable is killed.
//!
//! What is done between a fork and the start of a program has no safe wrapper, so this
//! module holds `unsafe` code.
#![allow(unsafe_code)]

use crate::usage::Meter;
use rustix::fd::{AsRawFd, FromRawFd, OwnedFd};
use rustix::fs::{Mode, OFlags, RawDir};
use rustix::io::{Errno, FdFlags};
use rustix::process::{Pid, WaitId, WaitIdOptions, WaitOptions, getpid, set_child_subreaper, setsid, wait, waitid};
use std::io::{self, PipeReader, Read};
use std::mem::MaybeUninit;
use std::os::fd::BorrowedFd;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, Command, ExitStatus};

unsafe extern "C" {
    /// `fork` for a process that is itself between a fork and an exec: it runs no handlers.
    fn _Fork() -> i32;
    fn _exit(status: i32) -> !;
    /// A set of signals is 1024 bits.
    fn sigprocmask(how: i32, set: *const [u64; 16], old: *mut [u64; 16]) -> i32;
}
const SIG_SETMASK: i32 = 2;

/// A command that was started, its holder, and its exit once it has one.
pub struct Session {
    holder: Child,
    root: i32,
    leader: i32,
    /// Where the holder says the command's exit.
    told: PipeReader,
    ended: bool,
    status: Option<ExitStatus>,
}

impl Session {
    /// Start `command` below a holder, as the leader of a new session, and so of a new
    /// process group.
    pub fn start(command: &mut Command) -> io::Result<Session> {
        let (mut told, tell) = io::pipe()?;
        let tell = OwnedFd::from(tell);
        let begin = move || {
            // A session of its own, so what stops the caller's group is not for the holder.
            setsid()?;
            set_child_subreaper(Some(getpid()))?;
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC;
            let open = rustix::fs::open(c"/proc/self/fd", flags, Mode::empty())?;
            // SAFETY: `_Fork` may be called here, and the holder's side never returns.
            match unsafe { _Fork() } {
                -1 => Err(io::Error::last_os_error()),
                0 => {
                    setsid()?;
                    Ok(())
                }
                leader => hold(leader, &tell, open),
            }
        };
        // SAFETY: between the fork and the exec this only makes system calls, on files the
        // closure owns or opens; it takes no lock and allocates nothing.
        unsafe { command.pre_exec(begin) };
        let mut holder = command.spawn()?;
        let root = i32::try_from(holder.id()).expect("a process id fits an i32");
        let mut leader = [0; 4];
        if let Err(error) = told.read_exact(&mut leader) {
            let _ = holder.wait();
            return Err(error);
        }
        rustix::io::ioctl_fionbio(&told, true)?;
        Ok(Session {
            holder,
            root,
            leader: i32::from_ne_bytes(leader),
            told,
            ended: false,
            status: None,
        })
    }

    /// The number of the session, of the process group and of the process that leads both.
    pub fn leader(&self) -> i32 {
        self.leader
    }

    /// The process all of the command descends from: its holder.
    pub fn root(&self) -> i32 {
        self.root
    }

    /// Whether the command has exited, or its holder has and will not say.
    pub fn ended(&mut self, _meter: &mut Meter) -> io::Result<bool> {
        if self.ended {
            return Ok(true);
        }
        let mut said = [0; SAID];
        match self.told.read(&mut said) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            Err(error) => return Err(error),
            // Written at once, so it is read whole or not at all.
            Ok(SAID) => {
                let [a, b, c, d, left] = said;
                self.status = Some(ExitStatus::from_raw(i32::from_ne_bytes([a, b, c, d])));
                // With nothing left below it the holder ends now: once it has, whoever asks
                // whether anything is left is told no.
                if left == 0 {
                    self.over(WaitIdOptions::empty());
                }
            }
            Ok(_) => {}
        }
        self.ended = true;
        Ok(true)
    }

    /// The command's exit, once it has ended.
    pub fn status(&self) -> Option<ExitStatus> {
        self.status
    }

    /// Whether the holder has ended. It is not reaped: what it says it used is still read.
    fn over(&self, options: WaitIdOptions) -> bool {
        let holder = Pid::from_raw(self.root).expect("a process id is positive");
        let ended = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT | options;
        matches!(waitid(WaitId::Pid(holder), ended), Ok(Some(_)))
    }

    /// Nothing more is asked of the command: what all of it used is read, if the holder has
    /// ended. Whether the holder ended because nothing was left, and was not killed.
    pub fn close(mut self, meter: &mut Meter) -> bool {
        if !self.over(WaitIdOptions::NOHANG) {
            return false;
        }
        meter.last_of_root();
        self.holder.wait().is_ok_and(|status| status.success())
    }
}

/// What the holder says once the command has exited: its status, and whether anything it
/// started is left.
const SAID: usize = 5;

/// Be the holder of `leader`: say its number to `tell`, then its exit, and end once every
/// process below this one has. `open` lists the files this process has.
fn hold(leader: i32, tell: &OwnedFd, open: OwnedFd) -> ! {
    // Only what cannot be refused ends it: it is there for as long as anything it holds.
    // SAFETY: the set is as large as the C library's, and nothing is written back.
    unsafe { sigprocmask(SIG_SETMASK, &[u64::MAX; 16], std::ptr::null_mut()) };
    close_the_callers(tell, open);
    let _ = rustix::io::write(tell, &leader.to_ne_bytes());
    loop {
        match wait(WaitOptions::empty()) {
            Ok(Some((pid, status))) if pid.as_raw_nonzero().get() == leader => {
                let left = loop {
                    match wait(WaitOptions::NOHANG) {
                        Ok(Some(_)) => {}
                        Ok(None) => break true,
                        Err(_) => break false,
                    }
                };
                let [a, b, c, d] = status.as_raw().to_ne_bytes();
                let _ = rustix::io::write(tell, &[a, b, c, d, u8::from(left)]);
                if !left {
                    break;
                }
            }
            Ok(_) | Err(Errno::INTR) => {}
            // It has no children.
            Err(_) => break,
        }
    }
    // SAFETY: it ends this process at once, and runs nothing of the program it was copied from.
    unsafe { _exit(0) }
}

/// Close every file but `tell` that is not for the command: those of whoever started it, one
/// of which says, by being closed, that the command was started, and another that provable
/// has ended.
fn close_the_callers(tell: &OwnedFd, open: OwnedFd) {
    let mut space = [MaybeUninit::<u8>::uninit(); 2048];
    let mut files = RawDir::new(&open, &mut space);
    while let Some(Ok(file)) = files.next() {
        let Some(number) = number(file.file_name().to_bytes()) else {
            continue;
        };
        if number == tell.as_raw_fd() || number == open.as_raw_fd() {
            continue;
        }
        // SAFETY: it was listed as open, and no other thread is here to close it.
        let borrowed = unsafe { BorrowedFd::borrow_raw(number) };
        if rustix::io::fcntl_getfd(borrowed).is_ok_and(|flags| flags.contains(FdFlags::CLOEXEC)) {
            // SAFETY: the same, and nothing here uses it again: this process never returns.
            drop(unsafe { OwnedFd::from_raw_fd(number) });
        }
    }
}

/// The number of an open file, by its name in the list. The list's own `.` and `..` have none.
fn number(name: &[u8]) -> Option<i32> {
    std::str::from_utf8(name).ok()?.parse().ok()
}
