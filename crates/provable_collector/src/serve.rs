//! The daemon: it listens on a socket and watches one process tree at a time for whoever
//! asks.
//!
//! An asker connects and says which process to follow (`provable_observe::ask` writes the
//! words). The daemon answers with the lines of `provable_observe::line`, the first saying whether it watches, and goes on
//! writing them as things happen until the watch ends:
//! - the asker closes its side: its lease closed (`lease`);
//! - the asker has not renewed for the backstop's time (`backstop`): a run that is stopped
//!   and still holds its lease does not keep the watch for ever;
//! - the asker is gone, or does not read: nothing is left to tell.
//!
//! Who may ask: a user may have a process of their own followed, and root any. The asker's
//! user is the one the system says is at the other end of the socket.
//!
//! While one tree is watched another asker is told so in the daemon's only line to it, and
//! is not made to wait.

use crate::kernel::Kernel;
use provable_observe::ask::{COUNT, OBSERVE, OBSERVE_WITH_USAGE, RENEW};
use provable_observe::usage::{Counts, Usage};
use provable_observe::watch::Watch;
use provable_observe::{line, now_ms};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How long a watch goes on with no word from its asker, unless told otherwise: three of
/// the renewals a run sends each minute.
pub const BACKSTOP: Duration = Duration::from_secs(180);
/// How long before that it says so.
const WARNING: Duration = Duration::from_secs(30);
/// How long an asker has to say what it asks, and to take what it is written.
const ASKER: Duration = Duration::from_secs(10);
/// How often the daemon looks at its clock when nothing happens.
const TURN: Duration = Duration::from_millis(100);
/// How long records gather after a look that found some, before the next look. A turn costs
/// much more than a record does: a tree that opens thousands of files in a second is written
/// in hundreds of turns, and not in one for each file. What the asker says is still heard at
/// once. It is also how long after a count that was asked for a mark is written, and so is
/// longer than `MARK_BEFORE_MS`: that mark is of a time after the asker asked.
const GATHER: Duration = Duration::from_millis(3);
const _: () = assert!(GATHER.as_millis() as i64 > MARK_BEFORE_MS);
/// How long after a mark of a quiet tree a second is written.
const MARK_AGAIN: Duration = Duration::from_secs(1);
/// How long before the look that found nothing waiting a mark is of: longer than a
/// record takes from its time being taken to its being written.
const MARK_BEFORE_MS: i64 = 2;
/// How often a watch that was asked what the tree uses says so.
const USAGE_EVERY: Duration = Duration::from_secs(1);
/// The most an asker may say.
const ASK_BYTES: usize = 1 << 16;

/// What the daemon reads records from: the kernel, or in a test something that stands for
/// it.
pub trait Source {
    /// Follow `root` and its descendants from now; those it already has, each with its
    /// parent. With `usage`, what the tree uses is counted from now too.
    fn follow(&mut self, root: u32, usage: bool) -> Result<Vec<(u32, u32)>, String>;
    /// The counters of what the tree uses, now: for a watch followed with `usage`.
    fn counts(&mut self) -> Option<Counts>;
    /// Stop following.
    fn release(&mut self);
    /// What can be waited on for a record.
    fn waits_on(&self) -> RawFd;
    /// Give each record that waits to `read`.
    fn read(&mut self, read: &mut dyn FnMut(&[u8])) -> usize;
    /// How many records have been dropped in all.
    fn dropped(&self) -> u64;
}

impl Source for Kernel {
    fn follow(&mut self, root: u32, usage: bool) -> Result<Vec<(u32, u32)>, String> {
        Kernel::follow(self, root, usage)
    }
    fn counts(&mut self) -> Option<Counts> {
        Kernel::counts(self)
    }
    fn release(&mut self) {
        Kernel::release(self);
    }
    fn waits_on(&self) -> RawFd {
        Kernel::waits_on(self)
    }
    fn read(&mut self, read: &mut dyn FnMut(&[u8])) -> usize {
        Kernel::read(self, read)
    }
    fn dropped(&self) -> u64 {
        Kernel::dropped(self)
    }
}

pub struct Options {
    pub socket: PathBuf,
    pub backstop: Duration,
    /// What the daemon says it is, in the first line of each watch.
    pub version: String,
}

/// The kernel's clock against the time of day: a record says when by the first, and a line
/// by the second.
struct Clock {
    /// Nanoseconds to add to the kernel's clock for nanoseconds since 1970.
    ahead_ns: i128,
}

impl Clock {
    fn read() -> Clock {
        let of = |clock: libc::clockid_t| {
            let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            // SAFETY: `time` is a timespec of this function's own.
            unsafe { libc::clock_gettime(clock, &mut time) };
            i128::from(time.tv_sec) * 1_000_000_000 + i128::from(time.tv_nsec)
        };
        Clock {
            ahead_ns: of(libc::CLOCK_REALTIME) - of(libc::CLOCK_MONOTONIC),
        }
    }

    /// When the record in `bytes` happened, in milliseconds since 1970; now, for bytes
    /// that hold no time.
    fn at_ms(&self, bytes: &[u8]) -> i64 {
        match bytes.get(0..8).and_then(|time| time.try_into().ok()) {
            Some(time) => {
                let since = i128::from(u64::from_le_bytes(time)) + self.ahead_ns;
                i64::try_from(since / 1_000_000).unwrap_or(i64::MAX)
            }
            None => now_ms(),
        }
    }
}

/// One asker and the watch it has.
struct Asker {
    stream: UnixStream,
    watch: Watch,
    /// When the watch stops of its own accord, unless renewed before.
    until: Instant,
    warned: bool,
    /// How many marks have been written since the tree last did anything, and when the
    /// last was.
    marks: u8,
    marked: Instant,
    /// What the tree uses, for an asker that asked, and when it was last said.
    usage: Option<(Usage, Instant)>,
    /// Whether the asker wants that said now.
    count: bool,
    /// Whether the last look found records: the next is then left a while to find more.
    gathers: bool,
    /// From when a mark is owed to an asker that asked for a count: it wants to know that it
    /// was told everything up to when it asked.
    owed: Option<Instant>,
}

/// Why a watch ended. `None` when there is no one to tell.
type Ended = Option<&'static str>;

/// Serve askers on `options.socket` from `source` until `stop` is set. `source` is the
/// error when the kernel did not take the programs: the daemon still answers, and tells
/// each asker why it cannot watch.
pub fn run<S: Source>(options: &Options, mut source: Result<S, String>, stop: &AtomicBool) -> Result<(), String> {
    let _ = std::fs::remove_file(&options.socket);
    let listener =
        UnixListener::bind(&options.socket).map_err(|error| format!("{}: {error}", options.socket.display()))?;
    // Its group may ask; who else may reach the socket is the folder's to say.
    std::fs::set_permissions(&options.socket, std::fs::Permissions::from_mode(0o660))
        .map_err(|error| format!("{}: {error}", options.socket.display()))?;
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("{}: {error}", options.socket.display()))?;
    let mut asker: Option<Asker> = None;
    while !stop.load(Ordering::Relaxed) {
        let mut waited = vec![poll_in(listener.as_raw_fd())];
        let mut wait = TURN;
        let mut heard = false;
        if let (Some(asker), Ok(source)) = (&asker, &source) {
            waited.push(poll_in(asker.stream.as_raw_fd()));
            // While records gather, only someone who has something to say is waited for.
            heard = asker.gathers && waits(&mut waited, GATHER);
            waited.push(poll_in(source.waits_on()));
            if let Some(owed) = asker.owed {
                wait = TURN.min(owed.saturating_duration_since(Instant::now()));
            }
        }
        if !heard {
            waits(&mut waited, wait);
        }
        while let Ok((stream, _)) = listener.accept() {
            if asker.is_some() {
                refuse(stream, "it watches another run now, and watches one at a time");
                continue;
            }
            asker = begin(stream, &mut source, options);
        }
        if let (Some(mut current), Ok(source)) = (asker.take(), &mut source) {
            match turn(&mut current, source, options.backstop) {
                Ok(()) => asker = Some(current),
                Err(ended) => finish(current, source, ended),
            }
        }
    }
    if let (Some(current), Ok(source)) = (asker.take(), &mut source) {
        finish(current, source, Some("stopped"));
    }
    let _ = std::fs::remove_file(&options.socket);
    Ok(())
}

fn poll_in(fd: RawFd) -> libc::pollfd {
    libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    }
}

/// Wait until one of `waited` has something to read, for no longer than `wait`: whether one
/// has.
fn waits(waited: &mut [libc::pollfd], wait: Duration) -> bool {
    let ms = wait.as_micros().div_ceil(1_000) as i32;
    // SAFETY: `waited` is a list of the caller's own, of the length given.
    unsafe { libc::poll(waited.as_mut_ptr(), waited.len() as libc::nfds_t, ms) > 0 }
}

/// Tell an asker why it is not watched for, in the one line it gets.
fn refuse(mut stream: UnixStream, why: &str) {
    let mut out = vec![];
    line::not_ready(&mut out, why);
    let _ = stream.set_write_timeout(Some(ASKER));
    let _ = stream.write_all(&out);
}

/// What an asker said: the process to follow, and whether to say what the tree uses
/// (`observe+usage` for `observe`). The folders it names after that are read and not yet
/// used: this daemon follows by descent alone, and says so.
fn asked(stream: &mut UnixStream) -> Result<(u32, bool), String> {
    let mut said = vec![];
    let mut some = [0u8; 4096];
    while !said.ends_with(b"\0\0") {
        if said.len() > ASK_BYTES {
            return Err("the asker said more than a request holds".into());
        }
        match stream.read(&mut some) {
            Ok(0) => return Err("the asker closed before it had asked".into()),
            Ok(count) => said.extend(&some[..count]),
            Err(error) => return Err(format!("the asker's request could not be read: {error}")),
        }
    }
    let mut words = said.split(|byte| *byte == 0);
    let usage = match words.next() {
        Some(word) if word == OBSERVE.as_bytes() => false,
        Some(word) if word == OBSERVE_WITH_USAGE.as_bytes() => true,
        _ => return Err("the asker's request is not one this collector reads".into()),
    };
    words
        .next()
        .and_then(|word| std::str::from_utf8(word).ok())
        .and_then(|word| word.parse::<u32>().ok())
        .filter(|process| *process > 0)
        .map(|process| (process, usage))
        .ok_or_else(|| "the asker named no process".into())
}

/// The user at the other end of `stream`, as the system says.
fn user_of(stream: &UnixStream) -> Option<u32> {
    let mut peer = libc::ucred { pid: 0, uid: 0, gid: 0 };
    let mut bytes = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: `peer` is a ucred of this function's own, and `bytes` its size.
    let answered = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut bytes,
        )
    };
    (answered == 0).then_some(peer.uid)
}

/// Whether the user `user` may have `process` followed: it is theirs, or they are root.
fn may_follow(user: u32, process: u32) -> Result<(), String> {
    if user == 0 {
        return Ok(());
    }
    match std::fs::metadata(format!("/proc/{process}")) {
        Ok(found) if found.uid() == user => Ok(()),
        Ok(_) => Err(format!("the process {process} is not the asker's own")),
        Err(_) => Err(format!("there is no process {process}")),
    }
}

/// Begin a watch for the asker on `stream`, or tell it why not.
fn begin<S: Source>(mut stream: UnixStream, source: &mut Result<S, String>, options: &Options) -> Option<Asker> {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(ASKER));
    let _ = stream.set_write_timeout(Some(ASKER));
    let (root, usage) = match asked(&mut stream) {
        Ok(asked) => asked,
        Err(why) => {
            refuse(stream, &why);
            return None;
        }
    };
    let allowed = match user_of(&stream) {
        Some(user) => may_follow(user, root),
        None => Err("the system did not say who asks".into()),
    };
    if let Err(why) = allowed {
        refuse(stream, &why);
        return None;
    }
    let source = match source {
        Ok(source) => source,
        Err(why) => {
            refuse(stream, why);
            return None;
        }
    };
    // What waits from before this watch is no part of it.
    source.read(&mut |_| {});
    let from_ms = now_ms();
    let mut watch = Watch::begin(from_ms, source.dropped());
    let already = match source.follow(root, usage) {
        Ok(already) => already,
        Err(why) => {
            refuse(stream, &why);
            return None;
        }
    };
    // What the tree uses is said from the counters as they are now.
    let usage = match (usage, source.counts()) {
        (false, _) => None,
        (true, Some(counts)) => Some(counts),
        (true, None) => {
            source.release();
            refuse(stream, "what the tree uses could not be counted");
            return None;
        }
    };
    let mut out = vec![];
    line::ready(
        &mut out,
        &options.version,
        usage
            .as_ref()
            .map(|counts| (USAGE_EVERY.as_millis() as u64, counts.energy_by(), counts.network)),
    );
    for (process, parent) in already {
        watch.already(&mut out, from_ms, process, parent);
    }
    if stream.write_all(&out).is_err() {
        source.release();
        return None;
    }
    Some(Asker {
        stream,
        watch,
        until: Instant::now() + options.backstop,
        warned: false,
        marks: 0,
        marked: Instant::now(),
        usage: usage.map(|counts| (Usage::begin(counts, from_ms), Instant::now())),
        count: false,
        gathers: false,
        owed: None,
    })
}

/// Read what the asker says without waiting: `RENEW` renews its lease, and `COUNT` asks
/// what the tree has used up to now.
fn heard(asker: &mut Asker, backstop: Duration) -> Result<(), Ended> {
    let mut said = [0u8; 256];
    loop {
        // SAFETY: `said` is a buffer of this function's own, of the length given.
        let count = unsafe {
            libc::recv(
                asker.stream.as_raw_fd(),
                said.as_mut_ptr().cast(),
                said.len(),
                libc::MSG_DONTWAIT,
            )
        };
        match count {
            0 => return Err(Some("lease")),
            count if count > 0 => {
                let said = &said[..count as usize];
                if said.contains(&RENEW) {
                    asker.until = Instant::now() + backstop;
                    asker.warned = false;
                }
                asker.count |= said.contains(&COUNT);
            }
            _ => {
                return match std::io::Error::last_os_error().kind() {
                    std::io::ErrorKind::WouldBlock => Ok(()),
                    std::io::ErrorKind::Interrupted => continue,
                    _ => Err(None),
                };
            }
        }
    }
}

/// Write the lines of every record that waits, and of what was dropped.
///
/// With `mark`, a tree that has gone quiet is said to have been written up to now: a
/// reader that waits for something later than a time would otherwise wait on a tree that
/// has no more to say. A mark is written when a look finds nothing waiting, once after the
/// tree last did anything and once more a little later, and not again until it does
/// something: a quiet tree does not fill the file. The mark's time is a little before the
/// look, since a record's time is taken a moment before the record is written. One is
/// written besides for each count the asker asked for, of a time after it asked.
fn written<S: Source>(asker: &mut Asker, source: &mut S, mark: bool) -> Result<(), Ended> {
    let owed = asker.owed.is_some_and(|from| from <= Instant::now());
    let clock = Clock::read();
    let looked_ms = now_ms();
    let mut said = vec![];
    let watch = &mut asker.watch;
    let records = source.read(&mut |bytes| watch.record(&mut said, clock.at_ms(bytes), bytes));
    asker.gathers = records > 0;
    // What was dropped is said before the records read with it: a reader stops at the first
    // thing later than what it reads for, and must have met this by then.
    let mut out = vec![];
    watch.dropped(&mut out, now_ms(), source.dropped());
    out.extend(said);
    if records > 0 || !out.is_empty() {
        asker.marks = 0;
    } else if mark && (owed || asker.marks == 0 || (asker.marks == 1 && asker.marked.elapsed() >= MARK_AGAIN)) {
        line::mark(&mut out, looked_ms - MARK_BEFORE_MS);
        asker.marks = asker.marks.saturating_add(1);
        asker.marked = Instant::now();
        if owed {
            asker.owed = None;
        }
    }
    if out.is_empty() {
        return Ok(());
    }
    // An asker that is gone, or that does not read, is not waited for.
    asker.stream.write_all(&out).map_err(|_| None)
}

/// Say what the tree used since it was last said: when that is `USAGE_EVERY` ago, or now
/// when the asker asked, or with `last`, at the end of a watch.
fn used<S: Source>(asker: &mut Asker, source: &mut S, last: bool) -> Result<(), Ended> {
    let asked = std::mem::take(&mut asker.count);
    let Some((usage, said)) = &mut asker.usage else {
        return Ok(());
    };
    if !last && !asked && said.elapsed() < USAGE_EVERY {
        return Ok(());
    }
    *said = Instant::now();
    let Some(counts) = source.counts() else {
        return Ok(());
    };
    let mut out = vec![];
    usage.take(&mut out, counts, now_ms(), asked);
    if out.is_empty() {
        return Ok(());
    }
    asker.stream.write_all(&out).map_err(|_| None)
}

/// One turn of a watch: what the asker said, what the kernel wrote, and the time.
fn turn<S: Source>(asker: &mut Asker, source: &mut S, backstop: Duration) -> Result<(), Ended> {
    let closed = heard(asker, backstop);
    written(asker, source, true)?;
    let asked = asker.count;
    used(asker, source, false)?;
    if asked {
        asker.owed = Some(Instant::now() + GATHER);
    }
    closed?;
    let now = Instant::now();
    if now >= asker.until {
        return Err(Some("backstop"));
    }
    let left = asker.until - now;
    if !asker.warned && left <= WARNING.min(backstop / 2) {
        asker.warned = true;
        let mut out = vec![];
        line::expiring(&mut out, now_ms(), left.as_secs());
        asker.stream.write_all(&out).map_err(|_| None)?;
    }
    Ok(())
}

/// End a watch: stop following, write what still waits, and say the last line.
fn finish<S: Source>(mut asker: Asker, source: &mut S, ended: Ended) {
    // The counters are read a last time while they still count.
    let used = match ended {
        Some(_) => used(&mut asker, source, true),
        None => Ok(()),
    };
    source.release();
    match ended {
        Some(ended) => {
            if used.is_ok() && written(&mut asker, source, false).is_ok() {
                let mut out = vec![];
                asker.watch.end(&mut out, now_ms(), ended);
                let _ = asker.stream.write_all(&out);
            }
        }
        None => {
            source.read(&mut |_| {});
        }
    }
}
