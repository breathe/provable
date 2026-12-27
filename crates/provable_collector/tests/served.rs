//! The daemon and the side of a run that asks it, as they are with each other: a real
//! socket, a real lease on a pipe, a real file. Only the kernel is stood in for, by a source
//! of records the test writes.
#![cfg(target_os = "linux")]

use provable_collector::serve::{self, Options, Source};
use provable_observe::ask::{self, Asked};
use provable_observe::record::{self, Record};
use provable_observe::usage::{Counts, Ran};
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, Read, Write};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What stands for the kernel: the test puts records in, and sees what is followed.
#[derive(Clone)]
struct Stood {
    records: Arc<Mutex<VecDeque<Vec<u8>>>>,
    /// While it is set there is always another record: an open by the process 7.
    endless: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
    /// The watches there are, by number: the process each follows, and whether it asked what
    /// the tree uses. And the counters as they are now, the same for each.
    followed: Arc<Mutex<BTreeMap<u32, (u32, bool)>>>,
    counts: Arc<Mutex<Counts>>,
    /// How often the daemon has looked for records.
    looks: Arc<AtomicU64>,
    /// Something to wait on, which can be read while a record waits.
    waits: Arc<(OwnedFd, OwnedFd)>,
}

impl Stood {
    fn new() -> Stood {
        let (read, write) = std::io::pipe().unwrap();
        Stood {
            records: Arc::default(),
            endless: Arc::default(),
            dropped: Arc::default(),
            followed: Arc::default(),
            counts: Arc::default(),
            looks: Arc::default(),
            waits: Arc::new((read.into(), write.into())),
        }
    }

    /// The processes that are followed, in the order of their watches' numbers.
    fn followed(&self) -> Vec<u32> {
        let followed = self.followed.lock().unwrap();
        followed.values().map(|(root, _)| *root).collect()
    }
}

struct Fake {
    stood: Stood,
}

impl Source for Fake {
    fn follow(&mut self, root: u32, usage: bool) -> Result<(u32, Vec<(u32, u32)>), String> {
        let mut followed = self.stood.followed.lock().unwrap();
        let number = (0..).find(|number| !followed.contains_key(number)).unwrap();
        followed.insert(number, (root, usage));
        Ok((number, vec![(root + 1, root)]))
    }
    fn counts(&mut self, watch: u32) -> Option<Counts> {
        self.stood
            .followed
            .lock()
            .unwrap()
            .get(&watch)?
            .1
            .then(|| self.stood.counts.lock().unwrap().clone())
    }
    fn release(&mut self, watch: u32) {
        self.stood.followed.lock().unwrap().remove(&watch);
    }
    fn waits_on(&self) -> RawFd {
        self.stood.waits.0.as_raw_fd()
    }
    fn read(&mut self, most: usize, read: &mut dyn FnMut(&[u8])) -> usize {
        self.stood.looks.fetch_add(1, Ordering::Relaxed);
        if self.stood.endless.load(Ordering::Relaxed) {
            for _ in 0..most {
                read(&open_now(7, b"/etc/hosts"));
            }
            return most;
        }
        let mut records = self.stood.records.lock().unwrap();
        let some = records.len().min(most);
        let waiting: Vec<Vec<u8>> = records.drain(..some).collect();
        // One byte stands for however many wait.
        if !waiting.is_empty() && records.is_empty() {
            let read = std::fs::File::from(self.stood.waits.0.try_clone().unwrap()).read(&mut [0u8]);
            assert_eq!(read.unwrap(), 1);
        }
        drop(records);
        for record in &waiting {
            read(record);
        }
        waiting.len()
    }
    fn dropped(&self) -> u64 {
        self.stood.dropped.load(Ordering::Relaxed)
    }
}

/// A daemon serving in a folder of the test's own, stopped when this is dropped.
struct Daemon {
    folder: PathBuf,
    socket: PathBuf,
    stood: Stood,
    stop: Arc<AtomicBool>,
    served: Option<std::thread::JoinHandle<Result<(), String>>>,
}

impl Daemon {
    fn start(name: &str, backstop: Duration, source: Option<Result<(), String>>) -> Daemon {
        // Short: a socket's path may hold about a hundred bytes.
        let folder = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let socket = folder.join("s");
        let stood = Stood::new();
        let stop = Arc::new(AtomicBool::new(false));
        let served = source.map(|source| {
            let options = Options {
                socket: socket.clone(),
                backstop,
                version: "7".into(),
            };
            let fake = source.map(|()| Fake { stood: stood.clone() });
            let stop = stop.clone();
            let served = std::thread::spawn(move || serve::run(&options, fake, &stop));
            until("the daemon listens", || socket.exists());
            served
        });
        Daemon {
            folder,
            socket,
            stood,
            stop,
            served,
        }
    }

    /// Ask as a run does, for `root`, writing to the file `out` in the
    /// daemon's folder. The lease it holds, and what it ends with.
    fn ask(&self, out: &str, root: u32) -> (std::io::PipeWriter, std::thread::JoinHandle<Result<(), String>>) {
        self.ask_with(out, root, false)
    }

    /// The same, saying whether to have what the tree uses said too.
    fn ask_with(
        &self,
        out: &str,
        root: u32,
        usage: bool,
    ) -> (std::io::PipeWriter, std::thread::JoinHandle<Result<(), String>>) {
        let asked = Asked {
            usage,
            root,
            under: vec![self.folder.clone()],
            socket: self.socket.clone(),
        };
        let (lease, held) = std::io::pipe().unwrap();
        let mut said = std::fs::File::create(self.folder.join(out)).unwrap();
        (held, std::thread::spawn(move || ask::run(&asked, lease, &mut said)))
    }

    fn lines(&self, out: &str) -> Vec<Value> {
        lines(&self.folder.join(out))
    }

    /// Send a record of a process that is of the first watch.
    fn send(&self, kind: u32, pid: u32, other: u32, name: &[u8]) {
        self.send_of(1, kind, pid, other, name);
    }

    /// Send a record of a process that is of the set of watches `watches`.
    fn send_of(&self, watches: u32, kind: u32, pid: u32, other: u32, name: &[u8]) {
        let mut records = self.stood.records.lock().unwrap();
        if records.is_empty() {
            let write = std::fs::File::from(self.stood.waits.1.try_clone().unwrap()).write(&[1]);
            assert_eq!(write.unwrap(), 1);
        }
        records.push_back(record::write(&Record {
            ktime_ns: 0,
            kind,
            pid,
            other,
            result: 0,
            flags: record::WHOLE,
            watches,
            name,
            walk: b"",
        }));
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(served) = self.served.take() {
            served.join().unwrap().unwrap();
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

fn lines(file: &Path) -> Vec<Value> {
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{line}: {error}")))
        .collect()
}

fn until(what: &str, mut holds: impl FnMut() -> bool) {
    let began = Instant::now();
    while !holds() {
        assert!(began.elapsed() < Duration::from_secs(20), "waited 20 s for: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The kinds of the lines, without the marks of a quiet tree: when those fall is a matter
/// of time.
fn kinds(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .map(|line| line["kind"].as_str().unwrap())
        .filter(|kind| *kind != "mark")
        .collect()
}

/// The lines of a kind.
fn of_kind<'a>(lines: &'a [Value], kind: &str) -> Vec<&'a Value> {
    lines.iter().filter(|line| line["kind"] == kind).collect()
}

const LONG: Duration = Duration::from_secs(600);

#[test]
fn a_run_is_watched_from_its_first_line_until_its_lease_closes() {
    let daemon = Daemon::start("watched", LONG, Some(Ok(())));
    let me = std::process::id();
    let (lease, asker) = daemon.ask("observed.jsonl", me);
    until("the first line", || !daemon.lines("observed.jsonl").is_empty());
    assert_eq!(
        daemon.lines("observed.jsonl")[0],
        json!({"kind":"observer","name":"provable-collector","version":"7","ready":true,
            "covers":["fork","exec","exit","open","look"],"follows":["descendants"]})
    );
    assert_eq!(daemon.stood.followed(), [me]);
    daemon.send(record::FORK, 500, me, b"");
    daemon.send(record::OPEN, 500, 0, b"/etc/hosts");
    // Lines are written as things happen: these are there while the lease is held.
    until("the open", || kinds(&daemon.lines("observed.jsonl")).len() >= 4);
    drop(lease);
    asker.join().unwrap().unwrap();
    let written: Vec<Value> = daemon
        .lines("observed.jsonl")
        .into_iter()
        .filter(|line| line["kind"] != "mark")
        .collect();
    assert_eq!(kinds(&written), ["observer", "fork", "fork", "open", "observed"]);
    // The process that descended from the run before the watch began.
    assert_eq!(
        (written[1]["pid"].clone(), written[1]["ppid"].clone()),
        (json!(me + 1), json!(me))
    );
    assert_eq!(written[3]["path"], json!("/etc/hosts"));
    let last = written.last().unwrap();
    assert_eq!(
        (last["ended"].clone(), last["events"].clone(), last["lost"].clone()),
        (json!("lease"), json!(3), json!(0))
    );
    // Nothing is followed once the lease has closed.
    until("the tree is let go", || daemon.stood.followed().is_empty());
}

/// A run that is watched may itself start one that is: what the inner one does is told to
/// both, and what the outer one does to it alone. Neither's end is the other's.
#[test]
fn a_run_inside_a_watched_run_is_watched_too_and_each_is_told_what_is_its_own() {
    let daemon = Daemon::start("two", LONG, Some(Ok(())));
    let me = std::process::id();
    let (outer_lease, outer) = daemon.ask("outer.jsonl", me);
    until("the outer is watched", || !daemon.lines("outer.jsonl").is_empty());
    let (inner_lease, inner) = daemon.ask_with("inner.jsonl", me, true);
    until("the inner is watched", || !daemon.lines("inner.jsonl").is_empty());
    assert_eq!(daemon.lines("inner.jsonl")[0]["ready"], json!(true));
    assert_eq!(daemon.stood.followed(), [me, me]);
    daemon.send_of(0b01, record::OPEN, 500, 0, b"/of/the/outer");
    daemon.send_of(0b11, record::OPEN, 501, 0, b"/of/both");
    // Of a watch that is over: it is nobody's.
    daemon.send_of(0b100, record::OPEN, 502, 0, b"/of/none");
    drop(inner_lease);
    inner.join().unwrap().unwrap();
    assert_eq!(daemon.stood.followed(), [me]);
    daemon.send_of(0b01, record::OPEN, 500, 0, b"/after/the/inner");
    drop(outer_lease);
    outer.join().unwrap().unwrap();
    let opened = |out: &str| -> Vec<String> {
        let lines = daemon.lines(out);
        assert_eq!(lines.last().unwrap()["ended"], json!("lease"), "{lines:?}");
        let opens = of_kind(&lines, "open");
        opens
            .iter()
            .map(|line| line["path"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(opened("inner.jsonl"), ["/of/both"]);
    assert_eq!(opened("outer.jsonl"), ["/of/the/outer", "/of/both", "/after/the/inner"]);
}

/// A run that is stopped reads nothing, and one that connects may be slow to say what it
/// asks: another run is watched as if neither were there.
#[test]
fn an_asker_that_does_not_read_or_does_not_ask_holds_up_no_other() {
    let daemon = Daemon::start("slow", LONG, Some(Ok(())));
    let me = std::process::id();
    let _silent = UnixStream::connect(&daemon.socket).unwrap();
    let mut stopped = UnixStream::connect(&daemon.socket).unwrap();
    stopped.write_all(format!("observe\0{me}\0\0").as_bytes()).unwrap();
    until("the first is watched", || daemon.stood.followed() == [me]);
    let (lease, asker) = daemon.ask("observed.jsonl", me);
    until("the second is watched", || !daemon.lines("observed.jsonl").is_empty());
    let began = Instant::now();
    // More than a socket holds, for the one that does not read.
    for number in 1..=20_000 {
        daemon.send_of(0b11, record::OPEN, number, 0, &[b'a'; 200]);
    }
    until("the last is written", || {
        let lines = std::fs::read_to_string(daemon.folder.join("observed.jsonl")).unwrap();
        lines.contains("\"pid\":20000,")
    });
    assert!(began.elapsed() < Duration::from_secs(8), "{:?}", began.elapsed());
    drop(lease);
    asker.join().unwrap().unwrap();
    // What it did not read was kept for it.
    let mut kept = String::new();
    stopped.shutdown(std::net::Shutdown::Write).unwrap();
    stopped.read_to_string(&mut kept).unwrap();
    assert_eq!(kept.matches("\"kind\":\"open\"").count(), 20_000);
    assert!(kept.trim_end().lines().last().unwrap().contains("\"ended\":\"lease\""));
}

/// An open of the first watch's, now by the kernel's clock.
fn open_now(pid: u32, name: &[u8]) -> Vec<u8> {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `time` is a timespec of this function's own.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    record::write(&Record {
        ktime_ns: time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64,
        kind: record::OPEN,
        pid,
        other: 0,
        result: 0,
        flags: record::WHOLE,
        watches: 1,
        name,
        walk: b"",
    })
}

/// A busy tree always has another record waiting. The run is told of what it did while it
/// goes on, and its watch ends when its lease does.
#[test]
fn a_run_is_told_what_it_does_while_it_goes_on_doing_it() {
    let daemon = Daemon::start("endless", LONG, Some(Ok(())));
    let mut run = UnixStream::connect(&daemon.socket).unwrap();
    run.write_all(format!("observe\0{}\0\0", std::process::id()).as_bytes())
        .unwrap();
    run.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    until("it is watched", || !daemon.stood.followed().is_empty());
    daemon.stood.endless.store(true, Ordering::Relaxed);
    let mut read = std::io::BufReader::new(run.try_clone().unwrap()).lines();
    let opens = |line: &String| line.contains("/etc/hosts");
    let told = read.by_ref().map(Result::unwrap).filter(opens).take(100_000).count();
    assert_eq!(told, 100_000);
    run.shutdown(std::net::Shutdown::Write).unwrap();
    let last = read.map(Result::unwrap).last().unwrap();
    assert!(last.contains("\"ended\":\"lease\""), "{last}");
}

/// A run too far behind in reading is not told of every file its processes open, and is told
/// how many and from when: it is still told of every process, and of all else once it has
/// caught up.
#[test]
fn a_run_that_falls_behind_is_told_what_it_missed_and_is_watched_on() {
    let daemon = Daemon::start("behind", LONG, Some(Ok(())));
    let mut run = UnixStream::connect(&daemon.socket).unwrap();
    run.write_all(format!("observe\0{}\0\0", std::process::id()).as_bytes())
        .unwrap();
    until("it is watched", || !daemon.stood.followed().is_empty());
    let sent = 30_000;
    for _ in 0..sent {
        daemon.send(record::OPEN, 7, 0, format!("/{}", "a".repeat(4_000)).as_bytes());
    }
    daemon.send(record::FORK, 8, 7, b"");
    until("all is read", || daemon.stood.records.lock().unwrap().is_empty());
    // The opens are many and long, and are only counted.
    let mut opened = 0;
    let mut lines = std::io::BufReader::new(run.try_clone().unwrap())
        .lines()
        .map(Result::unwrap)
        .filter(|line| {
            let open = line.contains("/aaaa");
            opened += u64::from(open);
            !open
        })
        .map(|line| serde_json::from_str::<Value>(&line).unwrap());
    let mut some: Vec<Value> = vec![];
    while !some.iter().any(|line| line["kind"] == "fork" && line["pid"] == 8) {
        some.push(lines.next().unwrap());
    }
    // Caught up.
    daemon.send(record::OPEN, 8, 0, b"/etc/after");
    run.shutdown(std::net::Shutdown::Write).unwrap();
    some.extend(lines);
    let missed: u64 = of_kind(&some, "lost")
        .iter()
        .map(|line| line["records"].as_u64().unwrap())
        .sum();
    assert!(missed > 0);
    assert_eq!(opened + missed, sent);
    assert!(some.iter().any(|line| line["path"] == "/etc/after"));
    let last = some.last().unwrap();
    assert_eq!((&last["ended"], &last["lost"]), (&json!("lease"), &json!(missed)));
}

#[test]
fn a_process_that_is_not_there_is_not_followed() {
    let daemon = Daemon::start("absent", LONG, Some(Ok(())));
    // No process has a number this large.
    let (_lease, asker) = daemon.ask("observed.jsonl", u32::MAX - 1);
    asker.join().unwrap().unwrap();
    let told = daemon.lines("observed.jsonl");
    assert_eq!(told.len(), 1);
    assert_eq!(told[0]["ready"], json!(false));
    assert!(
        told[0]["why"].as_str().unwrap().contains("there is no process"),
        "{told:?}"
    );
    assert!(daemon.stood.followed().is_empty());
}

#[test]
fn a_daemon_the_kernel_refused_says_why_to_whoever_asks() {
    let daemon = Daemon::start(
        "refused",
        LONG,
        Some(Err("the kernel did not take the programs: no".into())),
    );
    let (_lease, asker) = daemon.ask("observed.jsonl", std::process::id());
    asker.join().unwrap().unwrap();
    assert_eq!(
        daemon.lines("observed.jsonl"),
        [json!({"kind":"observer","name":"provable-collector","ready":false,
            "why":"the kernel did not take the programs: no"})]
    );
}

#[test]
fn a_lease_that_is_not_renewed_ends_at_the_backstop_and_one_that_is_does_not() {
    let daemon = Daemon::start("backstop", Duration::from_secs(1), Some(Ok(())));
    let me = std::process::id();
    // Renewed more often than the backstop, for longer than it: still watched.
    let (mut lease, asker) = daemon.ask("renewed.jsonl", me);
    for _ in 0..10 {
        std::thread::sleep(Duration::from_millis(250));
        lease.write_all(b"{\"renew\":true}\n").unwrap();
    }
    assert!(!kinds(&daemon.lines("renewed.jsonl")).contains(&"observed"));
    // Then held and not renewed: it says it will stop, and stops, while the lease is held.
    until("the backstop", || {
        kinds(&daemon.lines("renewed.jsonl")).contains(&"observed")
    });
    let written = daemon.lines("renewed.jsonl");
    assert_eq!(written.last().unwrap()["ended"], json!("backstop"));
    assert!(kinds(&written).contains(&"expiring"), "{written:?}");
    until("the tree is let go", || daemon.stood.followed().is_empty());
    asker.join().unwrap().unwrap();
    drop(lease);
}

/// A reader stops at the first thing later than what it reads for. What was dropped before a
/// thing was sent is therefore written before that thing, though both are read at once.
#[test]
fn what_was_dropped_is_said_before_what_was_sent_after_it() {
    let daemon = Daemon::start("lost-before", LONG, Some(Ok(())));
    let (lease, asker) = daemon.ask("observed.jsonl", std::process::id());
    until("the first line", || !daemon.lines("observed.jsonl").is_empty());
    for number in 1..=50 {
        daemon.stood.dropped.fetch_add(1, Ordering::Relaxed);
        daemon.send(record::EXIT, number, 0, b"");
        until("its line", || {
            daemon.lines("observed.jsonl").iter().any(|line| line["pid"] == number)
        });
    }
    drop(lease);
    asker.join().unwrap().unwrap();
    let mut said = 0;
    for line in daemon.lines("observed.jsonl") {
        match line["kind"].as_str() {
            Some("lost") => said += line["records"].as_u64().unwrap(),
            Some("exit") => assert!(line["pid"].as_u64().unwrap() <= said, "{line} after {said}"),
            _ => {}
        }
    }
    assert_eq!(said, 50);
}

#[test]
fn what_the_kernel_dropped_is_said_as_lost() {
    let daemon = Daemon::start("lost", LONG, Some(Ok(())));
    let (lease, asker) = daemon.ask("observed.jsonl", std::process::id());
    until("the first line", || !daemon.lines("observed.jsonl").is_empty());
    daemon.stood.dropped.store(7, Ordering::Relaxed);
    until("the lost line", || {
        kinds(&daemon.lines("observed.jsonl")).contains(&"lost")
    });
    drop(lease);
    asker.join().unwrap().unwrap();
    let written = daemon.lines("observed.jsonl");
    let lost: Vec<&Value> = written.iter().filter(|line| line["kind"] == "lost").collect();
    assert_eq!(lost.len(), 1);
    assert_eq!(lost[0]["records"], json!(7));
    assert_eq!(written.last().unwrap()["lost"], json!(7));
}

#[test]
fn a_daemon_that_is_stopped_says_so_in_its_last_line() {
    let mut daemon = Daemon::start("stopped", LONG, Some(Ok(())));
    let (_lease, asker) = daemon.ask("observed.jsonl", std::process::id());
    until("the first line", || !daemon.lines("observed.jsonl").is_empty());
    daemon.stop();
    asker.join().unwrap().unwrap();
    assert_eq!(
        daemon.lines("observed.jsonl").last().unwrap()["ended"],
        json!("stopped")
    );
}

#[test]
fn with_no_daemon_the_file_says_it_could_not_be_reached() {
    let daemon = Daemon::start("none", LONG, None);
    let (_lease, asker) = daemon.ask("observed.jsonl", std::process::id());
    asker.join().unwrap().unwrap();
    let told = daemon.lines("observed.jsonl");
    assert_eq!(told.len(), 1);
    assert_eq!(told[0]["ready"], json!(false));
    assert!(
        told[0]["why"].as_str().unwrap().contains("could not be reached"),
        "{told:?}"
    );
}

#[test]
fn a_daemon_gone_before_its_last_line_has_it_said_for_it() {
    let daemon = Daemon::start("died", LONG, None);
    // Something that answers as a daemon would, and is then gone in the middle of a line.
    let listener = UnixListener::bind(&daemon.socket).unwrap();
    let answered = std::thread::spawn(move || {
        let (mut asker, _) = listener.accept().unwrap();
        // It hears the request out, as a daemon does, before it answers.
        let mut said = vec![];
        while !said.ends_with(b"\0\0") {
            let mut some = [0u8; 256];
            let count = asker.read(&mut some).unwrap();
            assert!(count > 0, "the asker closed before it had asked");
            said.extend(&some[..count]);
        }
        asker
            .write_all(b"{\"kind\":\"observer\",\"name\":\"provable-collector\",\"version\":\"0\",\"ready\":true}\n{\"kind\":\"fork\",\"at_ms\":1,\"pi")
            .unwrap();
    });
    let (_lease, asker) = daemon.ask("observed.jsonl", std::process::id());
    answered.join().unwrap();
    asker.join().unwrap().unwrap();
    let written = std::fs::read_to_string(daemon.folder.join("observed.jsonl")).unwrap();
    let written: Vec<&str> = written.lines().collect();
    assert_eq!(written.len(), 3, "{written:?}");
    // The line that was cut is left as it was, on a line of its own, and the last line is whole.
    assert!(serde_json::from_str::<Value>(written[1]).is_err());
    let last: Value = serde_json::from_str(written[2]).unwrap();
    assert_eq!(
        (last["kind"].clone(), last["ended"].clone()),
        (json!("observed"), json!("died"))
    );
}

#[test]
fn a_tree_gone_quiet_is_marked_as_written_up_to_then_and_not_for_ever() {
    let daemon = Daemon::start("marked", LONG, Some(Ok(())));
    let me = std::process::id();
    let (lease, asker) = daemon.ask("observed.jsonl", me);
    // Nothing has happened yet, and a reader is still told how far has been written.
    until("the first mark", || {
        !of_kind(&daemon.lines("observed.jsonl"), "mark").is_empty()
    });
    let before = provable_observe::now_ms();
    daemon.send(record::FORK, 500, me, b"");
    until("a mark after the fork", || {
        let written = daemon.lines("observed.jsonl");
        let fork = written
            .iter()
            .rposition(|line| line["kind"] == "fork" && line["pid"] == 500);
        let mark = written.iter().rposition(|line| line["kind"] == "mark");
        matches!((fork, mark), (Some(fork), Some(mark)) if mark > fork)
            && written.last().unwrap()["at_ms"].as_i64().unwrap() >= before - 10
    });
    // Left quiet, it is marked once more and then no more: the file does not grow.
    std::thread::sleep(Duration::from_millis(2500));
    let written = daemon.lines("observed.jsonl");
    let fork = written
        .iter()
        .rposition(|line| line["kind"] == "fork" && line["pid"] == 500)
        .unwrap();
    assert_eq!(kinds(&written[fork + 1..]), Vec::<&str>::new());
    assert_eq!(written.len() - fork - 1, 2, "{written:?}");
    // A mark is no event, and none follows the last line.
    drop(lease);
    asker.join().unwrap().unwrap();
    let written = daemon.lines("observed.jsonl");
    assert_eq!(written.last().unwrap()["events"], json!(2));
    assert_eq!(written.last().unwrap()["kind"], json!("observed"));
}

#[test]
fn a_watch_asked_what_the_tree_uses_says_it_as_it_goes_and_at_its_end() {
    let daemon = Daemon::start("usage", LONG, Some(Ok(())));
    let me = std::process::id();
    let set = |ran: u64, package: u64| {
        *daemon.stood.counts.lock().unwrap() = Counts {
            ran: vec![Ran {
                process: me,
                born_ns: 1,
                ns: ran,
                received: ran / 1_000,
                sent: 5,
            }],
            busy: vec![[2 * ran, ran]],
            cores: vec![],
            package: Some(package),
            network: true,
        };
    };
    set(0, 1_000);
    let (lease, asker) = daemon.ask_with("observed.jsonl", me, true);
    until("the first line", || !daemon.lines("observed.jsonl").is_empty());
    // The first line says the kind is covered, how often, how energy is reckoned, and that
    // bytes are counted.
    assert_eq!(
        daemon.lines("observed.jsonl")[0],
        json!({"kind":"observer","name":"provable-collector","version":"7","ready":true,
            "covers":["fork","exec","exit","open","look","usage"],"follows":["descendants"],
            "usage":{"every_ms":1000,"energy":"package","network":true}})
    );
    // The tree runs 4 ms of the 8 ms anything ran, while the package draws 6000 µJ.
    set(4_000_000, 7_000);
    until("what was used", || {
        !of_kind(&daemon.lines("observed.jsonl"), "usage").is_empty()
    });
    let said = daemon.lines("observed.jsonl");
    let first = of_kind(&said, "usage")[0];
    assert_eq!(
        (
            &first["cpu_us"],
            &first["machine_cpu_us"],
            &first["energy_uj"],
            &first["package_uj"]
        ),
        (&json!(4_000), &json!(8_000), &json!(3_000), &json!(6_000))
    );
    assert_eq!(first["pids"], json!([[me, 4_000]]));
    // What it had sent before the watch began is not this watch's.
    assert_eq!(first["network"], json!([[me, 4_000, 0]]));
    assert!(first.get("cores_uj").is_none());
    // What it used after that is said when the watch ends, however soon that is.
    set(5_000_000, 7_500);
    drop(lease);
    asker.join().unwrap().unwrap();
    let said = daemon.lines("observed.jsonl");
    let used = of_kind(&said, "usage");
    let last = used.last().unwrap();
    assert_eq!(
        used.iter().map(|line| line["cpu_us"].as_u64().unwrap()).sum::<u64>(),
        5_000
    );
    assert_eq!(last["pids"], json!([[me, 1_000]]));
    assert_eq!(said.last().unwrap()["kind"], "observed");
}

/// A run asks for a count as each step ends, so that a step's last part of a second is
/// counted as its own: it is answered, and answered when nothing was used too.
#[test]
fn a_count_that_is_asked_for_is_said() {
    let daemon = Daemon::start("count", LONG, Some(Ok(())));
    let me = std::process::id();
    let (mut lease, asker) = daemon.ask_with("observed.jsonl", me, true);
    let used = || of_kind(&daemon.lines("observed.jsonl"), "usage").len();
    until("the first line", || !daemon.lines("observed.jsonl").is_empty());
    // Nothing the tree did is counted, so no line comes of itself, however long it waits:
    // each that comes is the answer.
    for asked in 1..=5 {
        lease.write_all(b"{\"count\":true}\n").unwrap();
        until("the count that was asked for", || used() == asked);
    }
    let said = daemon.lines("observed.jsonl");
    assert!(
        of_kind(&said, "usage").iter().all(|line| line["cpu_us"] == 0),
        "{said:?}"
    );
    drop(lease);
    asker.join().unwrap().unwrap();
}

/// A run asks for a count as a step ends, and then waits for something later than that end.
/// A tree that has gone quiet has nothing later to tell, and its marks may all be written.
#[test]
fn a_count_that_is_asked_for_is_followed_by_a_mark_later_than_the_asking() {
    let daemon = Daemon::start("count-mark", LONG, Some(Ok(())));
    let (mut lease, asker) = daemon.ask_with("observed.jsonl", std::process::id(), true);
    let marks = || {
        of_kind(&daemon.lines("observed.jsonl"), "mark")
            .iter()
            .map(|line| line["at_ms"].as_i64().unwrap())
            .collect::<Vec<i64>>()
    };
    until("the marks of a quiet tree", || marks().len() == 2);
    for _ in 0..3 {
        let asked_ms = provable_observe::now_ms();
        lease.write_all(b"{\"count\":true}\n").unwrap();
        until("a later mark", || marks().last().unwrap() > &asked_ms);
    }
    drop(lease);
    asker.join().unwrap().unwrap();
}

/// A turn of the daemon costs much more than a record does, so a tree that does thousands of
/// things in a second is not given a turn for each.
#[test]
fn records_that_come_close_together_are_read_together() {
    let daemon = Daemon::start("together", LONG, Some(Ok(())));
    let (lease, asker) = daemon.ask("observed.jsonl", std::process::id());
    until("the first line", || !daemon.lines("observed.jsonl").is_empty());
    let before = daemon.stood.looks.load(Ordering::Relaxed);
    let began = Instant::now();
    let mut sent = 0;
    while began.elapsed() < Duration::from_millis(300) {
        sent += 1;
        daemon.send(record::EXIT, sent, 0, b"");
        std::thread::sleep(Duration::from_micros(50));
    }
    let took = began.elapsed();
    let looks = daemon.stood.looks.load(Ordering::Relaxed) - before;
    drop(lease);
    asker.join().unwrap().unwrap();
    // Each is written, in the order it was sent.
    let said = daemon.lines("observed.jsonl");
    let exits: Vec<u64> = of_kind(&said, "exit")
        .iter()
        .map(|line| line["pid"].as_u64().unwrap())
        .collect();
    assert_eq!(exits, (1..=u64::from(sent)).collect::<Vec<_>>());
    assert!(
        u128::from(looks) <= took.as_millis() / 3 + 10,
        "{looks} looks for {sent} records in {took:?}"
    );
}

#[test]
fn a_watch_that_did_not_ask_what_the_tree_uses_is_told_nothing_of_it() {
    let daemon = Daemon::start("no-usage", LONG, Some(Ok(())));
    let me = std::process::id();
    *daemon.stood.counts.lock().unwrap() = Counts {
        ran: vec![Ran {
            process: me,
            born_ns: 1,
            ns: 9_000_000,
            ..Ran::default()
        }],
        busy: vec![[9_000_000, 9_000_000]],
        ..Counts::default()
    };
    let (lease, asker) = daemon.ask("observed.jsonl", me);
    until("the first line", || !daemon.lines("observed.jsonl").is_empty());
    drop(lease);
    asker.join().unwrap().unwrap();
    let said = daemon.lines("observed.jsonl");
    assert!(of_kind(&said, "usage").is_empty());
    assert!(said[0].get("usage").is_none());
}
