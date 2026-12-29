//! Following a command's processes on macOS, out of its process group if they leave it.
//!
//! kqueue reports that a watched process forked or exited, but not which child it made:
//! `NOTE_TRACK`, which followed forks itself, is gone since macOS 10.5. So each fork is
//! followed by listing the process's children and watching each new one, and each newly
//! watched process has its children listed too. What remains is a race: a process that
//! forks and exits before it is watched leaves its child to `launchd`, unseen.
//!
//! The system calls here have no safe wrapper that fits, so this module holds `unsafe` code.
#![allow(unsafe_code)]

use rustix::buffer::spare_capacity;
use rustix::event::kqueue::{Event, EventFilter, EventFlags, ProcessEvents, kevent, kqueue};
use rustix::fd::OwnedFd;
use rustix::process::Pid;
use std::collections::BTreeMap;
use std::ffi::{c_char, c_void};
use std::io;
use std::time::Duration;

use crate::Containment;
use crate::usage::Counts;

unsafe extern "C" {
    /// libproc (in libSystem): the ids of `ppid`'s children, written to `buffer`.
    fn proc_listchildpids(ppid: i32, buffer: *mut c_void, buffersize: i32) -> i32;
    /// libproc: the process's name, written to `buffer`; the length written, or 0.
    fn proc_name(pid: i32, buffer: *mut c_void, buffersize: u32) -> i32;
    /// libproc: what the process has used, written to `buffer` as the structure of version
    /// `flavor`; 0, or -1.
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut c_void) -> i32;
    /// The unit of the times above, as a ratio to a nanosecond: numerator, denominator.
    fn mach_timebase_info(ratio: *mut u32) -> i32;
    /// The system's value named `name`, written to `old`, and its length to `old_length`,
    /// which holds how many bytes there are; 0, or -1.
    fn sysctlbyname(
        name: *const c_char,
        old: *mut c_void,
        old_length: *mut usize,
        new: *const c_void,
        new_length: usize,
    ) -> i32;
}

/// The most children one listing returns. A process with more has the rest unwatched
/// until its next fork.
const MOST_CHILDREN: usize = 4096;

pub const CONTAINMENT: Containment = Containment::Followed;

/// The root of a command's processes is the command.
pub const HELD: bool = false;

/// How often the processes are read. A reading takes about a microsecond a process here, and
/// what one used since its last is lost when its parent takes its exit first.
pub const EVERY: Duration = Duration::from_millis(20);

/// A process's disk counts are its own alone, whatever it waited for.
pub const WAITED_DISK: bool = false;

/// Every process seen, by id, and whether it has exited.
pub struct Follower {
    queue: OwnedFd,
    seen: BTreeMap<i32, bool>,
    /// What each process that ended had used, read as it did.
    ended: Vec<(i32, Counts)>,
}

impl Follower {
    pub fn new() -> io::Result<Follower> {
        Ok(Follower {
            queue: kqueue()?,
            seen: BTreeMap::new(),
            ended: vec![],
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
            if added.is_err() {
                self.ended(pid);
            }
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
                self.ended(pid);
                self.seen.insert(pid, true);
            }
        }
    }

    /// Keep what `pid`, which has just ended, had used. The system still has it until the
    /// process's parent takes its exit, so this is asked at once and may come too late.
    fn ended(&mut self, pid: i32) {
        if let Some(counts) = read(pid) {
            self.ended.push((pid, counts));
        }
    }

    /// What the processes that ended since this was last asked had used.
    pub fn take_ended(&mut self) -> Vec<(i32, Counts)> {
        std::mem::take(&mut self.ended)
    }

    /// The processes that run, of those followed.
    pub fn tree(&self) -> Vec<i32> {
        self.live()
    }

    /// Nothing here says that for certain: it is judged by the processes seen.
    pub fn any_left(&self) -> Option<bool> {
        None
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

/// What the kernel says under `name`, when that is text.
pub fn said(name: &std::ffi::CStr) -> Option<String> {
    let mut buffer = [0u8; 256];
    let mut length = buffer.len();
    // SAFETY: `name` ends in a zero; `buffer` is valid for writes of `length` bytes, and
    // both outlive the call; nothing is set (`new` is null).
    let failed = unsafe {
        sysctlbyname(
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            &mut length,
            std::ptr::null(),
            0,
        )
    };
    let written = buffer.get(..length).filter(|_| failed == 0)?;
    let name = std::ffi::CStr::from_bytes_until_nul(written).ok()?;
    name.to_str().ok().map(str::to_owned)
}

/// What the kernel says under `name`, when that is a number of 64 bits.
pub fn number(name: &std::ffi::CStr) -> Option<u64> {
    let mut value = 0u64;
    let mut length = std::mem::size_of_val(&value);
    // SAFETY: `name` ends in a zero; `value` is valid for writes of `length` bytes, and both
    // outlive the call; nothing is set (`new` is null).
    let failed = unsafe { sysctlbyname(name.as_ptr(), (&raw mut value).cast(), &mut length, std::ptr::null(), 0) };
    (failed == 0 && length == std::mem::size_of_val(&value)).then_some(value)
}

/// How many seconds one unit of a process's times is: the unit differs by processor.
fn unit() -> f64 {
    static UNIT: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *UNIT.get_or_init(|| {
        let mut ratio = [0u32; 2];
        // SAFETY: `ratio` has the layout of `mach_timebase_info_data_t`, two `u32`s, and is
        // valid for writes for the call.
        let failed = unsafe { mach_timebase_info(ratio.as_mut_ptr()) };
        match failed == 0 && ratio[1] != 0 {
            true => f64::from(ratio[0]) / f64::from(ratio[1]) / 1e9,
            false => 1e-9,
        }
    })
}

/// `rusage_info_v6` of `<sys/resource.h>` as an array: an id of 16 bytes, then 44 counts,
/// then 12 kept for later, each 8 bytes.
pub(crate) const USAGE_WORDS: usize = 2 + 44 + 12;
const USAGE_VERSION: i32 = 6;

/// What process `pid` has used, while it runs or has ended and is not reaped: the system
/// keeps an ended process's counts until its parent has waited for it.
pub fn read(pid: i32) -> Option<Counts> {
    words(pid).map(|words| counts(&words))
}

/// The system's own structure of that.
pub(crate) fn words(pid: i32) -> Option<[u64; USAGE_WORDS]> {
    let mut words = [0u64; USAGE_WORDS];
    // SAFETY: `words` is as large as the structure this version writes, is aligned as it is
    // (its widest field is a `u64`), and outlives the call.
    let failed = unsafe { proc_pid_rusage(pid, USAGE_VERSION, words.as_mut_ptr().cast()) };
    (failed == 0).then_some(words)
}

/// What the system's counts say.
pub(crate) fn counts(words: &[u64; USAGE_WORDS]) -> Counts {
    let seconds = |at: usize| words[at] as f64 * unit();
    Counts {
        user: seconds(2),
        system: seconds(3),
        // What the system's own tools show as a process's memory: with what it asked of the
        // graphics processor, and without pages of files it can drop.
        memory: words[9],
        waited_user: seconds(12),
        waited_system: seconds(13),
        disk_read: words[18],
        // The system gives this as all disk traffic less what was read, two counts it does not
        // change together: read between the two, it is below zero, as a huge number. The next
        // reading has it right.
        disk_written: u64::try_from(words[19].cast_signed()).unwrap_or(0),
        energy: Some(words[42] as f64 / 1e9),
    }
}
