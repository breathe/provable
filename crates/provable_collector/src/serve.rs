//! The daemon: it listens on a socket and watches a process tree for each who asks, several
//! at once. One tree may be inside another.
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
//! No asker is waited for: one that is slow to ask, or to read what it is written, holds up
//! none of the others. What it has not read is kept for it, up to a bound.

use crate::kernel::Kernel;
use provable_observe::ask::{COUNT, OBSERVE, OBSERVE_WITH_USAGE, RENEW};
use provable_observe::record;
use provable_observe::usage::{Counts, Usage};
use provable_observe::watch::Watch;
use provable_observe::{line, now_ms};
use std::collections::VecDeque;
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
/// How long an asker has to say what it asks, and to take some of what it is written.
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
/// How much is kept for an asker that has not read it. One that is further behind is not
/// told what its processes open and look at, and is told that it was not: it is still told
/// which processes there are, so that all is seen again once it has caught up. One that
/// lets twice this gather is given up.
const UNREAD_BYTES: usize = 64 << 20;
/// The most records read before what they say is written. While a tree is busy there is
/// always another record, and an asker is told of each soon after.
const AT_ONCE: usize = 1 << 14;

/// What the daemon reads records from: the kernel, or in a test something that stands for
/// it.
pub trait Source {
    /// Follow `root` and its descendants from now: the number of the watch, which the records
    /// of its processes name, and the descendants there already are, each with its parent.
    /// With `usage`, what the tree uses is counted from now too.
    fn follow(&mut self, root: u32, usage: bool) -> Result<(u32, Vec<(u32, u32)>), String>;
    /// The counters of what a watch's tree uses, now: for one followed with `usage`.
    fn counts(&mut self, watch: u32) -> Option<Counts>;
    /// Stop following for a watch.
    fn release(&mut self, watch: u32);
    /// What can be waited on for a record.
    fn waits_on(&self) -> RawFd;
    /// Give the records that wait to `read`, and no more than `most`: how many there were.
    fn read(&mut self, most: usize, read: &mut dyn FnMut(&[u8])) -> usize;
    /// How many records have been dropped in all.
    fn dropped(&self) -> u64;
}

impl Source for Kernel {
    fn follow(&mut self, root: u32, usage: bool) -> Result<(u32, Vec<(u32, u32)>), String> {
        Kernel::follow(self, root, usage)
    }
    fn counts(&mut self, watch: u32) -> Option<Counts> {
        Kernel::counts(self, watch)
    }
    fn release(&mut self, watch: u32) {
        Kernel::release(self, watch);
    }
    fn waits_on(&self) -> RawFd {
        Kernel::waits_on(self)
    }
    fn read(&mut self, most: usize, read: &mut dyn FnMut(&[u8])) -> usize {
        Kernel::read(self, most, read)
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

/// A connection, and what is still to be written to it. Nothing here waits for the other
/// side.
struct Out {
    stream: UnixStream,
    unread: VecDeque<u8>,
    /// When it last took anything, or had taken all there was.
    took: Instant,
}

/// The other side is gone, or does not read.
struct Gone;

impl Out {
    fn to(stream: UnixStream) -> Out {
        Out {
            stream,
            unread: VecDeque::new(),
            took: Instant::now(),
        }
    }

    /// Write `bytes` after what is there already, as far as the other side takes them now.
    fn say(&mut self, bytes: &[u8]) -> Result<(), Gone> {
        self.unread.extend(bytes);
        self.write_on()
    }

    fn write_on(&mut self) -> Result<(), Gone> {
        while !self.unread.is_empty() {
            match self.stream.write(self.unread.as_slices().0) {
                Ok(count) => {
                    self.unread.drain(..count);
                    self.took = Instant::now();
                }
                Err(error) => match error.kind() {
                    std::io::ErrorKind::Interrupted => {}
                    std::io::ErrorKind::WouldBlock => {
                        let slow = self.took.elapsed() >= ASKER || self.unread.len() > 2 * UNREAD_BYTES;
                        return if slow { Err(Gone) } else { Ok(()) };
                    }
                    _ => return Err(Gone),
                },
            }
        }
        self.took = Instant::now();
        Ok(())
    }

    /// Write what is left, waiting for the other side as long as an asker is given.
    fn write_out(mut self) {
        let _ = self.stream.set_nonblocking(false);
        let _ = self.stream.set_write_timeout(Some(ASKER));
        let _ = self.stream.write_all(self.unread.make_contiguous());
    }
}

/// One that has connected and has not yet said all it asks.
struct Knocking {
    stream: UnixStream,
    said: Vec<u8>,
    since: Instant,
}

/// One asker and the watch it has.
struct Asker {
    out: Out,
    /// The watch's number, by which the kernel's records name it.
    number: u32,
    watch: Watch,
    /// The lines of what was read for it and is not yet written, and of how many records.
    said: Vec<u8>,
    records: usize,
    /// What it was not told because it was too far behind: how many records, from when to when.
    untold: Option<(u64, i64, i64)>,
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
    /// From when a mark is owed to an asker that asked for a count: it wants to know that it
    /// was told everything up to when it asked.
    owed: Option<Instant>,
}

impl Asker {
    /// Take in a record of one of its processes, which happened at `at_ms`.
    fn told(&mut self, at_ms: i64, bytes: &[u8]) {
        self.records += 1;
        if self.out.unread.len() + self.said.len() <= UNREAD_BYTES || record::of_a_process(bytes) {
            self.watch.record(&mut self.said, at_ms, bytes);
            return;
        }
        let (records, from_ms, _) = self.untold.unwrap_or((0, at_ms, at_ms));
        self.untold = Some((records + 1, from_ms.min(at_ms), at_ms));
    }
}

/// Why a watch ended. `None` when there is no one to tell.
type Ended = Option<&'static str>;

impl From<Gone> for Ended {
    fn from(_: Gone) -> Ended {
        None
    }
}

/// The daemon at work.
struct Serving<'a, S> {
    options: &'a Options,
    /// The error when the kernel did not take the programs: the daemon still answers, and
    /// tells each asker why it cannot watch.
    source: Result<S, String>,
    knocking: Vec<Knocking>,
    askers: Vec<Asker>,
    /// Those that were told the last there is to tell, and have not read it all.
    leaving: Vec<Out>,
    /// Up to when the last look read every record.
    looked_ms: i64,
    /// Whether it found any: the next is then left a while to find more.
    gathers: bool,
    /// Whether it left some for the next, which then does not wait.
    more: bool,
}

/// Serve askers on `options.socket` from `source` until `stop` is set.
pub fn run<S: Source>(options: &Options, source: Result<S, String>, stop: &AtomicBool) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", options.socket.display());
    let _ = std::fs::remove_file(&options.socket);
    let listener = UnixListener::bind(&options.socket).map_err(failed)?;
    // Its group may ask; who else may reach the socket is the folder's to say.
    std::fs::set_permissions(&options.socket, std::fs::Permissions::from_mode(0o660)).map_err(failed)?;
    listener.set_nonblocking(true).map_err(failed)?;
    let mut serving = Serving {
        options,
        source,
        knocking: vec![],
        askers: vec![],
        leaving: vec![],
        looked_ms: now_ms(),
        gathers: false,
        more: false,
    };
    while !stop.load(Ordering::Relaxed) {
        serving.wait(&listener);
        while let Ok((stream, _)) = listener.accept() {
            if stream.set_nonblocking(true).is_ok() {
                serving.knocking.push(Knocking {
                    stream,
                    said: vec![],
                    since: Instant::now(),
                });
            }
        }
        serving.answer();
        serving.turn();
        serving
            .leaving
            .retain_mut(|out| out.write_on().is_ok() && !out.unread.is_empty());
    }
    while !serving.askers.is_empty() {
        serving.finish(0, Some("stopped"));
    }
    serving.leaving.into_iter().for_each(Out::write_out);
    let _ = std::fs::remove_file(&options.socket);
    Ok(())
}

fn poll(fd: RawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd { fd, events, revents: 0 }
}

/// Wait until one of `waited` is ready, for no longer than `wait`: whether one is.
fn waits(waited: &mut [libc::pollfd], wait: Duration) -> bool {
    let ms = wait.as_micros().div_ceil(1_000) as i32;
    // SAFETY: `waited` is a list of the caller's own, of the length given.
    unsafe { libc::poll(waited.as_mut_ptr(), waited.len() as libc::nfds_t, ms) > 0 }
}

/// What an asker said: the process to follow, and whether to say what the tree uses
/// (`observe+usage` for `observe`). The folders it names after that are read and not yet
/// used: this daemon follows by descent alone, and says so.
fn asked(said: &[u8]) -> Result<(u32, bool), String> {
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

impl Knocking {
    /// Read on, without waiting: what it asks once it has said it, or why it is not heard.
    fn hear(&mut self) -> Option<Result<(u32, bool), String>> {
        let mut some = [0u8; 4096];
        while !self.said.ends_with(b"\0\0") {
            if self.said.len() > ASK_BYTES {
                return Some(Err("the asker said more than a request holds".into()));
            }
            match self.stream.read(&mut some) {
                Ok(0) => return Some(Err("the asker closed before it had asked".into())),
                Ok(count) => self.said.extend(&some[..count]),
                Err(error) => match error.kind() {
                    std::io::ErrorKind::Interrupted => {}
                    std::io::ErrorKind::WouldBlock if self.since.elapsed() < ASKER => return None,
                    std::io::ErrorKind::WouldBlock => {
                        return Some(Err(format!(
                            "the asker did not say what it asks in {} s",
                            ASKER.as_secs()
                        )));
                    }
                    _ => return Some(Err(format!("the asker's request could not be read: {error}"))),
                },
            }
        }
        Some(asked(&self.said))
    }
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

/// Read what the asker says without waiting: `RENEW` renews its lease, and `COUNT` asks
/// what the tree has used up to now.
fn heard(asker: &mut Asker, backstop: Duration) -> Result<(), Ended> {
    let mut said = [0u8; 256];
    loop {
        match asker.out.stream.read(&mut said) {
            Ok(0) => return Err(Some("lease")),
            Ok(count) => {
                let said = &said[..count];
                if said.contains(&RENEW) {
                    asker.until = Instant::now() + backstop;
                    asker.warned = false;
                }
                asker.count |= said.contains(&COUNT);
            }
            Err(error) => match error.kind() {
                std::io::ErrorKind::WouldBlock => return Ok(()),
                std::io::ErrorKind::Interrupted => {}
                _ => return Err(None),
            },
        }
    }
}

/// Write the lines of every record that was read for the asker, and of what was dropped:
/// `dropped` in all.
///
/// With `mark`, a tree that has gone quiet is said to have been written up to the look that
/// began at that time: a reader that waits for something later than a time would otherwise
/// wait on a tree that has no more to say. A mark is written when a look finds nothing of
/// the tree's waiting, once after the tree last did anything and once more a little later,
/// and not again until it does something: a quiet tree does not fill the file. The mark's
/// time is a little before the look, since a record's time is taken a moment before the
/// record is written. One is written besides for each count the asker asked for, of a time
/// after it asked.
fn written(asker: &mut Asker, dropped: u64, mark: Option<i64>) -> Result<(), Ended> {
    let owed = asker.owed.is_some_and(|from| from <= Instant::now());
    let records = std::mem::take(&mut asker.records);
    // What was dropped is said before the records read with it: a reader stops at the first
    // thing later than what it reads for, and must have met this by then.
    let mut out = vec![];
    asker.watch.dropped(&mut out, now_ms(), dropped);
    if let Some((records, from_ms, to_ms)) = asker.untold.take() {
        asker.watch.untold(&mut out, from_ms, to_ms, records);
    }
    out.append(&mut asker.said);
    if records > 0 || !out.is_empty() {
        asker.marks = 0;
    } else if let Some(looked_ms) = mark
        && (owed || asker.marks == 0 || (asker.marks == 1 && asker.marked.elapsed() >= MARK_AGAIN))
    {
        line::mark(&mut out, looked_ms - MARK_BEFORE_MS);
        asker.marks = asker.marks.saturating_add(1);
        asker.marked = Instant::now();
        if owed {
            asker.owed = None;
        }
    }
    Ok(asker.out.say(&out)?)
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
    let Some(counts) = source.counts(asker.number) else {
        return Ok(());
    };
    let mut out = vec![];
    usage.take(&mut out, counts, now_ms(), asked);
    Ok(asker.out.say(&out)?)
}

/// One turn of a watch, once what the kernel wrote for it was read: `closed` is what the
/// asker said of its lease before that.
fn turned<S: Source>(
    asker: &mut Asker,
    source: &mut S,
    backstop: Duration,
    looked_ms: i64,
    closed: Result<(), Ended>,
) -> Result<(), Ended> {
    written(asker, source.dropped(), Some(looked_ms))?;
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
        asker.out.say(&out)?;
    }
    Ok(())
}

impl<S: Source> Serving<'_, S> {
    /// Wait until there is something to do.
    fn wait(&self, listener: &UnixListener) {
        let mut waited = vec![poll(listener.as_raw_fd(), libc::POLLIN)];
        waited.extend(
            self.knocking
                .iter()
                .map(|one| poll(one.stream.as_raw_fd(), libc::POLLIN)),
        );
        waited.extend(
            self.leaving
                .iter()
                .map(|out| poll(out.stream.as_raw_fd(), libc::POLLOUT)),
        );
        waited.extend(self.askers.iter().map(|asker| {
            let events = match asker.out.unread.is_empty() {
                true => libc::POLLIN,
                false => libc::POLLIN | libc::POLLOUT,
            };
            poll(asker.out.stream.as_raw_fd(), events)
        }));
        let mut wait = TURN;
        if let (false, Ok(source)) = (self.askers.is_empty(), &self.source) {
            // While records gather, only someone who has something to say is waited for.
            if self.gathers && !self.more && waits(&mut waited, GATHER) {
                return;
            }
            waited.push(poll(source.waits_on(), libc::POLLIN));
            for owed in self.askers.iter().filter_map(|asker| asker.owed) {
                wait = wait.min(owed.saturating_duration_since(Instant::now()));
            }
            // What a look at another's beginning or end found is not left lying.
            if self.more || self.askers.iter().any(|asker| asker.records > 0) {
                wait = Duration::ZERO;
            }
        }
        waits(&mut waited, wait);
    }

    /// Hear those that have connected, and begin a watch for each that has said what it asks.
    fn answer(&mut self) {
        for mut one in std::mem::take(&mut self.knocking) {
            match one.hear() {
                None => self.knocking.push(one),
                Some(Ok((root, usage))) => self.begin(one.stream, root, usage),
                Some(Err(why)) => self.refuse(one.stream, &why),
            }
        }
    }

    /// Tell an asker why it is not watched for, in the one line it gets.
    fn refuse(&mut self, stream: UnixStream, why: &str) {
        let mut line = vec![];
        line::not_ready(&mut line, why);
        let mut out = Out::to(stream);
        if out.say(&line).is_ok() {
            self.leaving.push(out);
        }
    }

    /// Begin a watch for the asker on `stream`, or tell it why not.
    fn begin(&mut self, stream: UnixStream, root: u32, usage: bool) {
        let allowed = match user_of(&stream) {
            Some(user) => may_follow(user, root),
            None => Err("the system did not say who asks".into()),
        };
        if let Err(why) = allowed {
            return self.refuse(stream, &why);
        }
        // What waits from before this watch is no part of it.
        self.look_up_to_now();
        let from_ms = now_ms();
        let followed = self.source.as_mut().map_err(|why| why.clone()).and_then(|source| {
            let dropped = source.dropped();
            let (number, already) = source.follow(root, usage)?;
            // What the tree uses is said from the counters as they are now.
            let counts = match usage {
                true => source.counts(number).map(Some).ok_or_else(|| {
                    source.release(number);
                    "what the tree uses could not be counted".to_owned()
                })?,
                false => None,
            };
            Ok((Watch::begin(from_ms, dropped), number, already, counts))
        });
        let (mut watch, number, already, counts) = match followed {
            Ok(followed) => followed,
            Err(why) => return self.refuse(stream, &why),
        };
        let mut said = vec![];
        line::ready(
            &mut said,
            &self.options.version,
            counts
                .as_ref()
                .map(|counts| (USAGE_EVERY.as_millis() as u64, counts.energy_by(), counts.network)),
        );
        for (process, parent) in already {
            watch.already(&mut said, from_ms, process, parent);
        }
        let mut out = Out::to(stream);
        if out.say(&said).is_err() {
            if let Ok(source) = &mut self.source {
                source.release(number);
            }
            return;
        }
        self.askers.push(Asker {
            out,
            number,
            watch,
            said: vec![],
            records: 0,
            untold: None,
            until: Instant::now() + self.options.backstop,
            warned: false,
            marks: 0,
            marked: Instant::now(),
            usage: counts.map(|counts| (Usage::begin(counts, from_ms), Instant::now())),
            count: false,
            owed: None,
        });
    }

    /// Read the records that wait, [`AT_ONCE`] at most, and give each to the watches it is of.
    /// One that does not say whose it is may be anyone's, and each is told of it.
    fn look(&mut self) {
        let Ok(source) = &mut self.source else {
            return;
        };
        let clock = Clock::read();
        let began_ms = now_ms();
        let mut last_ms = i64::MIN;
        let askers = &mut self.askers;
        let records = source.read(AT_ONCE, &mut |bytes| {
            let watches = record::watches(bytes).unwrap_or(u32::MAX);
            last_ms = clock.at_ms(bytes);
            for asker in askers.iter_mut().filter(|asker| watches & (1 << asker.number) != 0) {
                asker.told(last_ms, bytes);
            }
        });
        self.gathers = records > 0;
        self.more = records == AT_ONCE;
        // What a look leaves is from after what it read.
        self.looked_ms = if self.more { began_ms.min(last_ms) } else { began_ms };
    }

    /// Read every record from before now.
    fn look_up_to_now(&mut self) {
        let now = now_ms();
        self.look();
        while self.more && self.looked_ms <= now {
            self.look();
        }
    }

    /// One turn of every watch: what each asker said, what the kernel wrote, and the time.
    fn turn(&mut self) {
        if self.askers.is_empty() {
            return;
        }
        let backstop = self.options.backstop;
        // What is asked is heard before the records are read, so that a watch whose lease has
        // closed has everything from before that.
        let closed: Vec<_> = self.askers.iter_mut().map(|asker| heard(asker, backstop)).collect();
        self.look();
        let looked_ms = self.looked_ms;
        let Ok(source) = &mut self.source else {
            return;
        };
        let turned: Vec<_> = self
            .askers
            .iter_mut()
            .zip(closed)
            .map(|(asker, closed)| turned(asker, source, backstop, looked_ms, closed))
            .collect();
        // From the last, so that the places of the others stay as they are.
        for (place, turned) in turned.into_iter().enumerate().rev() {
            if let Err(ended) = turned {
                self.finish(place, ended);
            }
        }
    }

    /// End the watch of the asker at `place`: stop following, write what still waits, and say
    /// the last line.
    fn finish(&mut self, place: usize, ended: Ended) {
        let (Some(asker), Ok(source)) = (self.askers.get_mut(place), &mut self.source) else {
            return;
        };
        if ended.is_none() {
            eprintln!(
                "provable-collector: a run is gone, or does not read what it is told ({} bytes wait): its watch ends",
                asker.out.unread.len()
            );
        }
        // The counters are read a last time while they still count.
        let told = ended.is_some() && used(asker, source, true).is_ok();
        source.release(asker.number);
        self.look_up_to_now();
        let mut asker = self.askers.remove(place);
        let dropped = self.source.as_ref().map_or(0, Source::dropped);
        if let Some(ended) = ended.filter(|_| told)
            && written(&mut asker, dropped, None).is_ok()
        {
            let mut out = vec![];
            asker.watch.end(&mut out, now_ms(), ended);
            if asker.out.say(&out).is_ok() {
                self.leaving.push(asker.out);
            }
        }
    }
}
