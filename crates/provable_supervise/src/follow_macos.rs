//! Following a command's processes on macOS, out of its process group if they leave it.
//!
//! kqueue reports that a watched process forked or exited, but not which child it made:
//! `NOTE_TRACK`, which followed forks itself, is gone since macOS 10.5. So each fork is
//! followed by listing the process's children and watching each new one, and each newly
//! watched process has its children listed too. What remains is a race: a process that
//! forks and exits before it is watched leaves its child to `launchd`, unseen.
//!
//! The two system calls here have no safe wrapper that fits, so this is the one module of
//! provable that holds `unsafe` code.
#![allow(unsafe_code)]

use rustix::buffer::spare_capacity;
use rustix::event::kqueue::{Event, EventFilter, EventFlags, ProcessEvents, kevent, kqueue};
use rustix::fd::OwnedFd;
use rustix::process::Pid;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::io;
use std::time::Duration;

use crate::Containment;

unsafe extern "C" {
    /// libproc (in libSystem): the ids of `ppid`'s children, written to `buffer`.
    fn proc_listchildpids(ppid: i32, buffer: *mut c_void, buffersize: i32) -> i32;
    /// libproc: the process's name, written to `buffer`; the length written, or 0.
    fn proc_name(pid: i32, buffer: *mut c_void, buffersize: u32) -> i32;
}

/// The most children one listing returns. A process with more has the rest unwatched
/// until its next fork.
const MOST_CHILDREN: usize = 4096;

pub const CONTAINMENT: Containment = Containment::Followed;

/// Every process seen, by id, and whether it has exited.
pub struct Follower {
    queue: OwnedFd,
    seen: BTreeMap<i32, bool>,
}

impl Follower {
    pub fn new() -> io::Result<Follower> {
        Ok(Follower {
            queue: kqueue()?,
            seen: BTreeMap::new(),
        })
    }

    /// Watch `pid` for forks and exit, and then its children, unless seen already.
    pub fn watch(&mut self, pid: i32) {
        let mut pending = vec![pid];
        while let Some(pid) = pending.pop() {
            if self.seen.contains_key(&pid) {
                continue;
            }
            let Some(raw) = Pid::from_raw(pid) else { continue };
            let change = Event::new(
                EventFilter::Proc {
                    pid: raw,
                    flags: ProcessEvents::FORK | ProcessEvents::EXIT,
                },
                EventFlags::ADD,
                std::ptr::null_mut(),
            );
            let mut none: Vec<Event> = Vec::new();
            // SAFETY: the event names a process, not a file descriptor, so nothing it refers
            // to can be closed while the queue holds it; its user data is null and never read.
            let added = unsafe { kevent(&self.queue, &[change], &mut none, Some(Duration::ZERO)) };
            // An error means it has exited already (ESRCH), or cannot be watched.
            self.seen.insert(pid, added.is_err());
            if added.is_ok() {
                pending.extend(children(pid));
            }
        }
    }

    /// Take the events that come within `timeout`: watch the children of what forked, and
    /// mark what exited.
    pub fn wait(&mut self, timeout: Duration) {
        let mut events: Vec<Event> = Vec::with_capacity(64);
        // SAFETY: as in `watch`; no change is passed, only events read. The events fill the
        // vector's spare capacity (a plain `&mut Vec` would offer only its length, 0).
        let taken = unsafe { kevent(&self.queue, &[], spare_capacity(&mut events), Some(timeout)) };
        if taken.is_err() {
            // Interrupted by a signal (EINTR): the caller looks at its flag and waits again.
            return;
        }
        for event in events {
            let EventFilter::Proc { pid, flags } = event.filter() else {
                continue;
            };
            let pid = pid.as_raw_nonzero().get();
            if flags.contains(ProcessEvents::FORK) {
                for child in children(pid) {
                    self.watch(child);
                }
            }
            if flags.contains(ProcessEvents::EXIT) {
                self.seen.insert(pid, true);
            }
        }
    }

    /// The processes seen that have not exited.
    pub fn live(&self) -> Vec<i32> {
        self.seen
            .iter()
            .filter(|(_, exited)| !**exited)
            .map(|(pid, _)| *pid)
            .collect()
    }
}

/// The children of `pid` now.
fn children(pid: i32) -> Vec<i32> {
    let mut buffer = vec![0i32; MOST_CHILDREN];
    let bytes = i32::try_from(std::mem::size_of_val(buffer.as_slice())).expect("fits");
    // SAFETY: `buffer` is valid for writes of `bytes` bytes and outlives the call.
    let returned = unsafe { proc_listchildpids(pid, buffer.as_mut_ptr().cast(), bytes) };
    // The result counts ids in some macOS versions and bytes in others; the buffer started
    // zeroed, so taking that many entries and dropping zeros is right either way.
    let returned = usize::try_from(returned).unwrap_or(0);
    buffer.into_iter().take(returned).filter(|&child| child > 0).collect()
}

/// The name of process `pid`, or empty when it has none or has gone.
pub fn name(pid: i32) -> String {
    let mut buffer = [0u8; 256];
    let size = u32::try_from(buffer.len()).expect("fits");
    // SAFETY: `buffer` is valid for writes of `size` bytes and outlives the call.
    let written = unsafe { proc_name(pid, buffer.as_mut_ptr().cast(), size) };
    let written = usize::try_from(written).unwrap_or(0).min(buffer.len());
    String::from_utf8_lossy(&buffer[..written]).into_owned()
}
