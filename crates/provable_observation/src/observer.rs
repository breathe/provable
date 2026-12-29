//! An observer of what a run's processes do: something with the privilege to watch the
//! kernel, which a run asks to watch it and reads from.
//!
//! The provable that runs a check has no such privilege. It asks the machine's collector,
//! where there is one, a service with that one privilege and nothing else to do
//! (`provable_collector`), over its socket (`provable_observe::ask`). `provable prove
//! --observer PROGRAM` starts a program of the machine's own instead, for a system provable
//! has no collector for. Both write the same lines to the run's file, and this is all that
//! is asked of a program:
//!
//! - It is started as `PROGRAM --root PID --out FILE --under DIR …`, with a pipe on its
//!   standard input. `PID` is the provable that runs the checks. It follows that process
//!   and every process descended from it from the moment it is ready. Each `DIR` is a
//!   folder of the run's own: one that can also follows a program there that the system
//!   starts, which descends from nothing of the run's, and writes its `fork` with
//!   `"adopted"` saying why. Once it is, provable opens a file with
//!   a long path beside `FILE` and looks for that open with the path whole: a kernel's
//!   trace may cut a long path short, and an observer that cannot be shown to report one
//!   whole observes nothing for the run. The pipe is its lease: when it closes, because
//!   the run ended or provable died, it stops watching, writes its last line and exits.
//!   Nothing is left watching by a run that is gone, and no length is agreed beforehand.
//! - It appends one JSON object to a line of `FILE`, as things happen, and does not hold
//!   one back for long: a reader of the file is woken by the next event.
//!   - first, `{"kind":"observer","name":…,"version":…,"ready":true}`, or `"ready":false`
//!     with `"why"` and then nothing more, where it cannot watch (the kernel has one trace
//!     buffer, and another tool may hold it);
//!   - `{"kind":"fork","at_ms":…,"pid":…,"ppid":…}` for every new process, however it was
//!     made, and `{"kind":"exec",…,"pid":…,"path":…}`, `{"kind":"exit",…,"pid":…}`;
//!   - `{"kind":"open","at_ms":…,"pid":…,"path":…,"mode":"r"|"w"|"rw"}` for every open that
//!     succeeded, with the file's whole path; `"ok":false` for one that failed,
//!     `"resolved":false` for a path it could not make whole, and `"as_asked":true` for a
//!     path that is only the name as the program gave it, links along it not followed;
//!   - `{"kind":"look","at_ms":…,"pid":…,"path":…}`, with the same three, for a file
//!     asked about and not opened (`stat`, `access`), where it covers that. An open or a
//!     look with `"as_asked":true` and no `"ok":false` was asked for, and how that came out
//!     was not seen: it is taken to be both;
//!   - `{"kind":"lost","at_ms":…}` when the kernel says events were dropped, with
//!     `"from_ms"` where that is known only to have been at some time since then: a step
//!     that ran in any part of that time lost them;
//!   - `{"kind":"mark","at_ms":…}` when everything before that time has been written, for
//!     one that writes only the events of the tree it follows: a step is read once
//!     something later than its end is written, and a quiet tree writes nothing later;
//!   - `{"kind":"usage","at_ms":…,"cpu_us":…,"machine_cpu_us":…,"pids":[[PID,US],…]}`, with
//!     `"energy_uj"` and `"cores_uj"` or `"package_uj"`, for one that covers `usage`: what
//!     the tree used since the last such line. Provable writes `{"count":true}` on the pipe
//!     as each step's command ends, and such an observer answers with one at once;
//!   - last, `{"kind":"observed","from_ms":…,"to_ms":…,"events":…,"ended":…}`, where
//!     `ended` is why it stopped: `lease`, or what stopped it while its lease was held.
//!
//!   It may stop of its own accord after a time. Provable writes `{"renew":true}` and a
//!   newline on the pipe each minute while the run lives, which moves that time on.
//!
//!   `at_ms` is milliseconds since 1970.
//!
//! A step's part of it is the opens of the step's command and of the processes that descend
//! from it, so steps can run beside one another. An observer that follows anything besides
//! descendants cannot say which step an adopted process belongs to: its run does one step at
//! a time, and a step has every process that started while its command ran. Of those opens,
//! the files outside the step's own folders, the Nix store and the devices are what the step
//! record lists: by the folder they are in, and by path. That is a finding, as marked data
//! is: recorded, and deciding nothing.

pub use crate::seen::{Commanded, Places, Within, attributed};
use crate::seen::{Reached, Seen};
use provable_steps::output::{Observed, Used};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long an observer has to say it is ready.
const READY: Duration = Duration::from_secs(10);
/// How long a step waits for the observer to have written up to the step's end.
const CATCH_UP: Duration = Duration::from_secs(2);
/// How long an observer has to write its last line and exit once its lease closes.
const LAST: Duration = Duration::from_secs(5);
/// How often a run renews its lease on its observer.
const RENEW: Duration = Duration::from_secs(60);

/// The waits between looks at the file an observer writes. What it writes comes mostly within
/// a few milliseconds of the last, so the first waits are short, and longer when it is quiet.
const SOONEST: Duration = Duration::from_millis(1);
const LATEST: Duration = Duration::from_millis(20);

/// The largest an observer's file is kept past its run: 1 MiB.
pub const KEPT_BYTES: u64 = 1 << 20;
/// The most paths one step's record lists.
pub const PATH_LIMIT: usize = 200;

pub(crate) fn yes() -> bool {
    true
}

/// One line an observer writes.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Line {
    Observer {
        #[serde(default)]
        name: String,
        #[serde(default)]
        version: String,
        ready: bool,
        #[serde(default)]
        why: Option<String>,
        /// The kinds of event it writes: what it does not cover it does not see.
        #[serde(default)]
        covers: Vec<String>,
        /// Which processes it follows: `descendants`, and what else it said.
        #[serde(default)]
        follows: Vec<String>,
        /// How it reckons what the tree uses, when it covers that (`usage`).
        #[serde(default)]
        usage: Option<Reckoned>,
    },
    /// What the tree used in the time before `at_ms` since the last such line: processor
    /// time in all and by process, in microseconds, and energy in microjoules.
    Usage {
        at_ms: i64,
        #[serde(default)]
        cpu_us: u64,
        #[serde(default)]
        machine_cpu_us: u64,
        /// The tree's part of the energy, and what it is a part of: what the cores drew
        /// where each is counted, or the package.
        #[serde(default)]
        energy_uj: Option<u64>,
        #[serde(default)]
        cores_uj: Option<u64>,
        #[serde(default)]
        package_uj: Option<u64>,
        #[serde(default)]
        pids: Vec<(i64, u64)>,
        /// Each process that had bytes from another machine or gave it some: how many it
        /// received, and sent.
        #[serde(default)]
        network: Vec<(i64, u64, u64)>,
    },
    Fork {
        at_ms: i64,
        pid: i64,
        ppid: i64,
        /// Why it follows a process that does not descend from the run, when it does: the
        /// system started it, and its program is in a folder of the run's.
        #[serde(default)]
        adopted: Option<String>,
    },
    Exec {
        #[serde(default)]
        pid: i64,
        /// The program the process now runs.
        #[serde(default)]
        path: String,
    },
    Exit {},
    Open {
        at_ms: i64,
        pid: i64,
        path: String,
        #[serde(default)]
        mode: String,
        /// False for an open that failed (the file was looked for and not opened).
        #[serde(default = "yes")]
        ok: bool,
        /// False when the observer could not make the path whole.
        #[serde(default = "yes")]
        resolved: bool,
        /// True when the path is the name as the program gave it, from the folder it
        /// started at, and no file was opened to ask the kernel where that led: a link
        /// along the name was not followed, so the file meant may be another.
        #[serde(default)]
        as_asked: bool,
    },
    /// A file asked about and not opened: whether it is there, or what it is (`stat`,
    /// `access`, a link read). A program that finds its work done asks this of what it
    /// depends on and opens none of it.
    Look {
        at_ms: i64,
        pid: i64,
        path: String,
        /// False when what was asked about is not there.
        #[serde(default = "yes")]
        ok: bool,
        #[serde(default = "yes")]
        resolved: bool,
        #[serde(default)]
        as_asked: bool,
    },
    Lost {
        at_ms: i64,
        /// The first time it may have been, when that is not `at_ms`.
        #[serde(default)]
        from_ms: Option<i64>,
    },
    /// Everything that happened before `at_ms` has been written: said by an observer that
    /// writes only one tree's events, where nothing later may come to show a reader that a
    /// quiet step was written to its end.
    Mark {
        at_ms: i64,
    },
    /// It will stop of its own accord at a time, unless its lease is renewed before then.
    Expiring {},
    Observed {
        /// Why it stopped: `lease` when its lease closed, and anything else (`backstop`,
        /// `died`) when it stopped while the run still held it.
        #[serde(default)]
        ended: Option<String>,
    },
}

/// How an observer that covers `usage` counts what the tree uses, as its first line says.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Reckoned {
    /// What the energy is divided from: `cores`, `package`, or `none` where the processor
    /// counts none.
    #[serde(default)]
    pub energy: String,
    /// Whether it counts what is sent and received.
    #[serde(default)]
    pub network: bool,
}

/// The most kinds of unplaced open one step's record lists.
pub const UNPLACED_LIMIT: usize = 40;

/// A lease held on an observer: its pipe, written to every so often for as long as the
/// run lives, and closed when this is dropped. An observer may stop of its own accord
/// after a time, so that it cannot watch for ever where something has gone wrong, and a
/// line on the pipe (`{"renew":true}`) moves that time on. A run that is alive says so
/// more often than any such time, so one never stops under a run that still wants it;
/// one that is stopped, and says nothing, is let go of.
///
/// The run may also ask on it for a count of what the tree has used up to now
/// (`{"count":true}`), of an observer that covers `usage`.
struct Lease {
    asking: Option<std::sync::mpsc::Sender<()>>,
    kept: Option<std::thread::JoinHandle<()>>,
}

impl Lease {
    fn keep<W: std::io::Write + Send + 'static>(mut pipe: W, every: Duration) -> Lease {
        use std::sync::mpsc::RecvTimeoutError::{Disconnected, Timeout};
        let (asking, asked) = std::sync::mpsc::channel::<()>();
        let kept = std::thread::spawn(move || {
            let mut renewed = Instant::now();
            loop {
                // Counts asked for do not put the renewal off.
                let line: &[u8] = match asked.recv_timeout(every.saturating_sub(renewed.elapsed())) {
                    Ok(()) => b"{\"count\":true}\n",
                    Err(Timeout) => {
                        renewed = Instant::now();
                        b"{\"renew\":true}\n"
                    }
                    Err(Disconnected) => break,
                };
                // An observer that is gone has closed its end: there is no lease to keep.
                if pipe.write_all(line).and_then(|()| pipe.flush()).is_err() {
                    break;
                }
            }
        });
        Lease {
            asking: Some(asking),
            kept: Some(kept),
        }
    }

    /// Ask for a count now. An observer that is gone is found out by what it wrote.
    fn count(&self) {
        if let Some(asking) = &self.asking {
            let _ = asking.send(());
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        drop(self.asking.take());
        if let Some(kept) = self.kept.take() {
            let _ = kept.join();
        }
    }
}

/// Who a run asks to watch it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Asked {
    /// The machine's collector, which listens on this socket.
    Collector(PathBuf),
    /// A program of the machine's own (`--observer PROGRAM`).
    Program(PathBuf),
}

impl Asked {
    /// This machine's collector, when it has one that this user can reach: a run that was
    /// told nothing is watched only then. Whether it answers is found by asking it.
    pub fn collector_here() -> Option<Asked> {
        let socket = Path::new(provable_observe::SOCKET);
        socket.exists().then(|| Asked::Collector(socket.into()))
    }

    /// The words that have another provable watched as this one is, for a command that starts
    /// one to do its work. One that is not watched on a machine with a collector was told not
    /// to be, and says so; on any other there is nothing to say.
    pub fn words(watched: Option<&Asked>) -> Vec<String> {
        Asked::said(watched, Asked::collector_here().is_some())
    }

    /// `words`, on a machine that has a collector or has none.
    fn said(watched: Option<&Asked>, collector: bool) -> Vec<String> {
        match watched {
            Some(Asked::Collector(_)) => vec!["--observe".into()],
            Some(Asked::Program(program)) => vec!["--observer".into(), program.display().to_string()],
            None if collector => vec!["--no-observe".into()],
            None => vec![],
        }
    }
}

impl std::fmt::Display for Asked {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Asked::Collector(_) => write!(f, "the machine's collector"),
            Asked::Program(program) => write!(f, "{}", program.display()),
        }
    }
}

/// What an observer's lines come from: the program started, whose file is read as it writes
/// it, or this process's own thread that reads what the collector answers.
enum Writer {
    Program(Child, Following),
    Asking(Option<std::thread::JoinHandle<Result<(), String>>>),
}

impl Writer {
    /// How it ended, once it has: nothing more will be written, and all that was is read.
    fn ended(&mut self) -> Option<String> {
        match self {
            Writer::Program(child, following) => {
                let status = child.try_wait().ok().flatten()?;
                following.end();
                Some(format!("it ended ({status})"))
            }
            Writer::Asking(asking) if asking.as_ref().is_some_and(|asking| !asking.is_finished()) => None,
            Writer::Asking(asking) => Some(match asking.take().map(std::thread::JoinHandle::join) {
                Some(Ok(Err(why))) => why,
                Some(Err(_)) => "asking it panicked".into(),
                Some(Ok(Ok(()))) | None => "it ended".into(),
            }),
        }
    }

    /// Stop it, when it did not end by itself. A thread cannot be stopped: its lease is
    /// closed by now, and it ends when the collector does its part or is gone.
    fn stop(&mut self) {
        if let Writer::Program(child, following) = self {
            let _ = child.kill();
            let _ = child.wait();
            following.end();
        }
    }
}

/// The run's end of a lease's pipe.
type Pipe = Box<dyn std::io::Write + Send>;

impl Asked {
    /// Have the descendants of this process watched, and what is seen read into `reading`,
    /// by way of the file `out`. `under` are the run's own folders.
    fn begin(&self, reading: &Arc<Reading>, out: &Path, under: Vec<PathBuf>) -> Result<(Writer, Pipe), String> {
        let reader = Reader {
            reading: Arc::clone(reading),
            part: vec![],
        };
        let file = fs::File::create(out).map_err(|error| format!("{}: {error}", out.display()))?;
        match self {
            Asked::Program(program) => {
                let following = Following::begin(reader, out)?;
                let mut child = Command::new(program)
                    .arg("--root")
                    .arg(std::process::id().to_string())
                    .arg("--out")
                    .arg(out)
                    .args(
                        under
                            .into_iter()
                            .flat_map(|folder| ["--under".into(), folder.into_os_string()]),
                    )
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .map_err(|error| format!("it could not be started: {error}"))?;
                let pipe = child.stdin.take().ok_or("it was started with no pipe")?;
                Ok((Writer::Program(child, following), Box::new(pipe)))
            }
            Asked::Collector(socket) => {
                let asked = provable_observe::ask::Asked {
                    root: std::process::id(),
                    under,
                    socket: socket.clone(),
                    usage: true,
                };
                let (queue, said) = std::sync::mpsc::sync_channel(QUEUED);
                let mut copied = Copied {
                    reader: queue,
                    out: out.to_owned(),
                    file: Some(file),
                    bytes: 0,
                };
                let (lease, pipe) = std::io::pipe().map_err(|error| format!("a pipe: {error}"))?;
                let asking = std::thread::spawn(move || {
                    let reading = std::thread::spawn(move || {
                        let mut reader = reader;
                        said.iter().for_each(|bytes: Vec<u8>| reader.take(&bytes));
                    });
                    let asked = provable_observe::ask::run(&asked, lease, &mut copied);
                    // All that was said is read by the time this ends.
                    drop(copied);
                    reading.join().map_err(|_| "reading what it said panicked")?;
                    asked
                });
                Ok((Writer::Asking(Some(asking)), Box::new(pipe)))
            }
        }
    }
}

/// An observer that watches a run.
pub struct Observer {
    writer: Writer,
    lease: Option<Lease>,
    reading: Arc<Reading>,
    out: PathBuf,
    pub name: String,
    pub version: String,
    pub covers: Vec<String>,
    pub follows: Vec<String>,
    /// How it counts what the tree uses, when it covers `usage`.
    counts: Option<Reckoned>,
    /// The length of the path it reported whole before any step.
    pub proven_path_bytes: usize,
    /// How long it took to say it was ready: a part of the run with a measured length.
    pub ready_seconds: f64,
}

impl Observer {
    /// Ask `asked` to watch this process's descendants, writing to
    /// `<run_dir>/observed.jsonl`, and wait for it to say it is ready. The error is why the
    /// run is not observed; the run goes on without.
    ///
    /// `under` are the run's own folders, where its steps make the programs they run: the
    /// observer is given each that exists, and one that can follows a program there that
    /// the system starts for a step, which descends from nothing of the run's.
    pub fn start(asked: &Asked, run_dir: &Path, under: &[PathBuf]) -> Result<Observer, String> {
        // The folder as the kernel names it: what the observer reports of a file in it is
        // compared with this.
        let run_dir = fs::canonicalize(run_dir).map_err(|error| format!("{}: {error}", run_dir.display()))?;
        let out = run_dir.join("observed.jsonl");
        let began = Instant::now();
        let under = under
            .iter()
            .filter_map(|folder| fs::canonicalize(folder).ok())
            .collect();
        let root = i64::from(std::process::id());
        let reading = Arc::new(Reading::of(root, &out.with_file_name(probe_name())));
        let (mut writer, pipe) = asked.begin(&reading, &out, under)?;
        let said = loop {
            // One that has ended has written all it will, and that is read by then.
            let ended = writer.ended();
            let read = reading.read();
            if let Some(first) = &read.first {
                break first.clone().map_err(|()| "its first line is not one".to_owned());
            }
            if let Some(how) = ended {
                break Err(format!("{how} before it said it was ready"));
            }
            if began.elapsed() > READY {
                break Err(format!("it had not said it was ready after {} s", READY.as_secs()));
            }
            drop(reading.more(read, LATEST));
        };
        let stop = |mut writer: Writer, pipe: Pipe, why: String| {
            drop(pipe);
            writer.stop();
            Err(why)
        };
        match said {
            Ok(Line::Observer {
                name,
                version,
                ready: true,
                covers,
                follows,
                usage,
                ..
            }) => match reading.proven(&out) {
                Ok(proven_path_bytes) => Ok(Observer {
                    writer,
                    lease: Some(Lease::keep(pipe, RENEW)),
                    reading,
                    out,
                    name,
                    version,
                    counts: covers
                        .iter()
                        .any(|kind| kind == provable_observe::line::USAGE)
                        .then(|| {
                            usage.unwrap_or_else(|| Reckoned {
                                energy: provable_observe::usage::BY_NOTHING.into(),
                                network: false,
                            })
                        }),
                    covers,
                    follows,
                    proven_path_bytes,
                    ready_seconds: began.elapsed().as_secs_f64(),
                }),
                Err(why) => stop(writer, pipe, why),
            },
            Ok(Line::Observer { why, .. }) => stop(
                writer,
                pipe,
                format!(
                    "it cannot watch: {}",
                    why.unwrap_or_else(|| "it did not say why".into())
                ),
            ),
            Ok(_) => stop(writer, pipe, "its first line does not say what it is".into()),
            Err(why) => stop(writer, pipe, why),
        }
    }

    /// Whether a process is followed only for what it descends from, so that each belongs to
    /// one step whatever runs beside it. An observer that also follows what the system starts
    /// in the run's folders does not say for which step that was, and is given one step at a
    /// time.
    pub fn by_descent(&self) -> bool {
        self.follows == provable_observe::line::FOLLOWS
    }

    /// How far what the observer wrote is read now, for a step that has not started yet.
    pub fn place(&self) -> u64 {
        self.reading.read().seen.place()
    }

    /// Wait until the observer has written up to the end of the step whose command was
    /// `ran`, which it does a little behind, and counted what was used up to then. It is
    /// given up on once it says nothing later for [`CATCH_UP`]. What has been read by then,
    /// and whether it reached the step's end, and counted.
    fn caught_up(&self, ran: &Commanded) -> (MutexGuard<'_, SoFar>, bool, bool) {
        let mut read = self.reading.read();
        let (mut latest, mut since) = (read.seen.latest_ms, Instant::now());
        loop {
            let reached = read.seen.latest_ms > ran.ended_ms;
            let counted = self.counts.is_none() || read.seen.counted_ms >= ran.ended_ms;
            if !reached && read.seen.latest_ms > latest {
                (latest, since) = (read.seen.latest_ms, Instant::now());
            }
            match CATCH_UP.checked_sub(since.elapsed()) {
                Some(left) if !(reached && counted) && read.seen.ended.is_none() => {
                    read = self.reading.more(read, left);
                }
                _ => return (read, reached, counted),
            }
        }
    }

    /// What was observed of the step whose command was `ran`: the opens of the process this
    /// one started for it and of every one descended from that, with those under none of
    /// `own` (the step's folders, the store) listed. With no leader, of every process this
    /// one started while it ran. A step is asked about once.
    ///
    /// An observer that said its last while the run still held its lease stopped watching
    /// of its own accord: the step is then not observed, and the error says why it stopped.
    ///
    /// With `inputs`, the folder the step's command worked in: also every path there its
    /// processes opened or asked about, relative to it, when that is known to be all of
    /// them (nothing lost, late, unread or unplaced there); none when it is not.
    pub fn step(
        &self,
        ran: &Commanded,
        own: &[PathBuf],
        inputs: Option<&Path>,
        hidden: Option<&Path>,
    ) -> Result<(Observed, Option<BTreeSet<String>>), String> {
        // What the step used is counted now, and not at the observer's next second: the
        // count that says it is the first made after the step's end.
        if let (Some(_), Some(lease)) = (&self.counts, &self.lease) {
            lease.count();
        }
        let (mut read, reached, counted) = self.caught_up(ran);
        if let Some(ended) = &read.seen.ended {
            return Err(format!(
                "the observer stopped watching before the step's end ({}), while the run still held its lease",
                ended.as_deref().unwrap_or("it did not say why")
            ));
        }
        let behind = !reached;
        let places = Places {
            own,
            system: SYSTEM,
            not_system: NOT_SYSTEM,
            hidden,
        };
        let (mut observed, within) = read.seen.step(ran, &places, self.proven_path_bytes, inputs);
        drop(read);
        // Provable started the step's command, so at least one process descends from this
        // one in the step's time. With none, the observer did not write the command's
        // start (it was lost, or written late), and what it wrote of the step is not the
        // step's: saying that nothing was opened would be saying what was not seen.
        if observed.processes == 0 {
            return Err(format!(
                "the observer wrote no process started by this run while the step's command ran{}",
                match (observed.lost, behind) {
                    (true, _) => ": events were lost",
                    (false, true) => ": it had not written up to the step's end",
                    (false, false) => ", though it wrote later things and said nothing was lost",
                }
            ));
        }
        if let Some(system) = &mut observed.system {
            system.build = system_build();
        }
        observed.observer = self.name.clone();
        observed.version = self.version.clone();
        observed.covers = self.covers.clone();
        observed.follows = self.follows.clone();
        observed.behind = behind;
        // One that does not say it covers this is not read as though it did.
        observed.used = self.counts.as_ref().map(|counts| {
            // Where no count holds any of the step's processes, nothing is known to be whole.
            let whole = observed.used.is_some() && counted && !observed.lost && !behind && observed.unread == 0;
            let used = observed.used.take().unwrap_or_default();
            Used {
                energy_by: counts.energy.clone(),
                received_bytes: counts.network.then(|| used.received_bytes.unwrap_or(0)),
                sent_bytes: counts.network.then(|| used.sent_bytes.unwrap_or(0)),
                whole,
                ..used
            }
        });
        // What it opened or asked about in the folder its command works in is all of it
        // only when nothing of the step's was lost, late or unplaced there.
        let within = (inputs.is_some() && within.whole && !observed.lost && !behind && observed.unread == 0)
            .then_some(within.paths);
        Ok((observed, within))
    }

    /// Close the lease and wait for the observer to write its last line and exit; whether
    /// it did.
    pub fn end(mut self) -> bool {
        drop(self.lease.take());
        let began = Instant::now();
        while self.writer.ended().is_none() {
            if began.elapsed() > LAST {
                self.writer.stop();
                break;
            }
            drop(self.reading.more(self.reading.read(), LATEST));
        }
        // Each step holds its part. Every event of a run can be large, and is the run's
        // alone: past the limit it is removed with the run's end, so none accrues per run.
        if fs::metadata(&self.out).is_ok_and(|file| file.len() > KEPT_BYTES) {
            let _ = fs::remove_file(&self.out);
        }
        self.reading.read().seen.ended.is_some()
    }
}

/// The name of the file a run opens to prove its observer: as long as a file's name may
/// be on the systems provable runs on, so that the whole path is longer than any a step
/// is likely to open.
pub fn probe_name() -> String {
    format!("probe_{}", "p".repeat(234))
}

/// What a run has read of its observer so far, and who waits for more of it.
struct Reading {
    read: Mutex<SoFar>,
    news: Condvar,
}

struct SoFar {
    seen: Seen,
    /// Its first line, which says what it is.
    first: Option<Result<Line, ()>>,
    /// The path this process opens to prove it, until it has.
    probe: Option<String>,
    /// The nearest thing it said of that: the open itself, or one of a path that starts as
    /// the probe's does and is not it; and whether it is the open, with its path whole.
    near: Option<(String, bool)>,
}

impl SoFar {
    /// Add an open or a look, which may be of the file this process opened to prove it.
    fn reached(&mut self, reached: &Reached) {
        if let Some(probe) = &self.probe
            && reached.is_open()
            && reached.pid == i64::from(std::process::id())
            && (reached.path == *probe || reached.path.contains("/probe_p"))
        {
            let whole = reached.path == *probe && reached.resolved;
            if whole || self.near.is_none() {
                self.near = Some((reached.path.to_string(), whole));
            }
        }
        self.seen.reached(reached);
    }
}

impl Reading {
    fn of(root: i64, probe: &Path) -> Reading {
        Reading {
            read: Mutex::new(SoFar {
                seen: Seen::of(root),
                first: None,
                probe: Some(probe.to_string_lossy().into_owned()),
                near: None,
            }),
            news: Condvar::new(),
        }
    }

    fn read(&self) -> MutexGuard<'_, SoFar> {
        self.read.lock().expect("no reader panics")
    }

    /// Wait until more is read, for at most `time`.
    fn more<'a>(&self, read: MutexGuard<'a, SoFar>, time: Duration) -> MutexGuard<'a, SoFar> {
        self.news.wait_timeout(read, time).expect("no reader panics").0
    }

    /// Add what whole lines say.
    fn take(&self, lines: &[u8]) {
        // Parsed before anyone who waits for more is kept from it.
        let lines: Vec<_> = lines
            .split_inclusive(|byte| *byte == b'\n')
            .map(|line| Reached::read(line).ok_or_else(|| Box::new(serde_json::from_slice(line).map_err(|_| ()))))
            .collect();
        let mut read = self.read();
        for line in lines {
            if read.first.is_none() {
                read.first = Some(line.as_ref().err().map_or(Err(()), |line| (**line).clone()));
            }
            match &line {
                Ok(reached) => read.reached(reached),
                Err(line) => match line.as_ref().as_ref().ok().and_then(Reached::of) {
                    Some(reached) => read.reached(&reached),
                    None => read.seen.take(line),
                },
            }
        }
        self.news.notify_all();
    }

    /// Prove the observer before any step relies on it: open a file with a long path beside
    /// `out` and look for that open, by this process, with the path whole. A kernel's trace
    /// may cut a long path short, and an observer that passes a cut path on would have a
    /// step's files listed under names that are not theirs. The length of the path it
    /// reported whole, or why the run is not observed.
    fn proven(&self, out: &Path) -> Result<usize, String> {
        let probe = out.with_file_name(probe_name());
        let path = probe.to_string_lossy().into_owned();
        fs::write(&probe, "").map_err(|error| format!("{path}: {error}"))?;
        // Held open until the observer has said its part: one that has to ask the system for
        // the path of an open file can then do so, and what is tested is the observer and not
        // how soon it looked.
        let opened = fs::File::open(&probe);
        let began = Instant::now();
        let mut read = self.read();
        while !matches!(read.near, Some((_, true)))
            && let Some(left) = CATCH_UP.checked_sub(began.elapsed())
        {
            read = self.more(read, left);
        }
        read.probe = None;
        let near = read.near.take();
        drop(read);
        let _ = fs::remove_file(&probe);
        opened.map_err(|error| format!("{path}: {error}"))?;
        match near {
            Some((_, true)) => Ok(path.len()),
            Some((said, false)) => Err(format!(
                "it did not report a path of {} bytes whole: this process opened {path} and it wrote {said} ({} bytes)",
                path.len(),
                said.len()
            )),
            None => Err(format!(
                "it did not report an open this process made, of a path of {} bytes, within {} s",
                path.len(),
                CATCH_UP.as_secs()
            )),
        }
    }
}

/// Reads what an observer writes, as it comes: each line once, when it is whole.
struct Reader {
    reading: Arc<Reading>,
    /// The start of a line whose end has not come.
    part: Vec<u8>,
}

impl Reader {
    fn take(&mut self, bytes: &[u8]) {
        let whole = bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
        let (mut lines, rest) = bytes.split_at(whole);
        // The line begun before is finished first, by itself.
        if !self.part.is_empty()
            && let Some(end) = lines.iter().position(|byte| *byte == b'\n')
        {
            let (first, others) = lines.split_at(end + 1);
            self.part.extend(first);
            self.reading.take(&self.part);
            self.part.clear();
            lines = others;
        }
        if !lines.is_empty() {
            self.reading.take(lines);
        }
        self.part.extend(rest);
    }
}

/// How many pieces of what the collector says, of 64 KiB at most, wait to be read: 256 MiB.
/// A run's processes may do a million things in a second, which is more than is read in one
/// on a busy machine. The collector keeps less for each run, and tells it nothing of what
/// is over that, so what it says is taken from it at once and read in turn.
const QUEUED: usize = 4096;

/// Takes what the collector says, to be read, with a copy in the run's file. The file is
/// there to be looked at when something is wrong with an observer. It is given up once it is
/// over [`KEPT_BYTES`], so a run that does a great deal writes no more than that.
struct Copied {
    reader: std::sync::mpsc::SyncSender<Vec<u8>>,
    out: PathBuf,
    file: Option<fs::File>,
    bytes: u64,
}

impl std::io::Write for Copied {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.reader.send(bytes.to_vec()).map_err(std::io::Error::other)?;
        self.bytes += bytes.len() as u64;
        if self.bytes > KEPT_BYTES
            && let Some(file) = self.file.take()
        {
            drop(file);
            fs::remove_file(&self.out)?;
        }
        if let Some(file) = &mut self.file {
            file.write_all(bytes)?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Reads the file a program writes, for as long as it writes it.
struct Following {
    until: Option<std::sync::mpsc::Sender<()>>,
    reading: Option<std::thread::JoinHandle<()>>,
}

impl Following {
    fn begin(mut reader: Reader, out: &Path) -> Result<Following, String> {
        use std::io::Read;
        let mut file = fs::File::open(out).map_err(|error| format!("{}: {error}", out.display()))?;
        let (until, ended) = std::sync::mpsc::channel::<()>();
        let reading = std::thread::spawn(move || {
            let mut some = vec![0; 1 << 16];
            let mut wait = SOONEST;
            loop {
                // Whether it had ended before this look, which then finds all it wrote.
                let last = matches!(ended.recv_timeout(wait), Err(RecvTimeoutError::Disconnected));
                wait = (wait * 2).min(LATEST);
                while let Ok(count @ 1..) = file.read(&mut some) {
                    reader.take(&some[..count]);
                    wait = SOONEST;
                }
                if last {
                    break;
                }
            }
        });
        Ok(Following {
            until: Some(until),
            reading: Some(reading),
        })
    }

    /// Read what is left. The program has ended.
    fn end(&mut self) {
        drop(self.until.take());
        if let Some(reading) = self.reading.take() {
            let _ = reading.join();
        }
    }
}

impl Drop for Following {
    fn drop(&mut self) {
        self.end();
    }
}

/// The folders that hold the operating system as it was shipped, where this system keeps
/// it apart: on macOS the sealed system volume, which is signed, read-only, and the same
/// on every machine with the same build of the system. A file there is not this
/// machine's: it is fixed by the system's build, which the record names. Elsewhere none:
/// on a system built by Nix what the system ships is in the store.
#[cfg(target_os = "macos")]
const SYSTEM: &[&str] = &["/System", "/usr", "/bin", "/sbin"];
#[cfg(not(target_os = "macos"))]
const SYSTEM: &[&str] = &[];
/// And the folders under those that are this machine's own after all.
const NOT_SYSTEM: &[&str] = &["/usr/local"];

/// The build of the operating system, where its sealed folders say it.
fn system_build() -> Option<String> {
    let said = fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    let after = said.split("<key>ProductBuildVersion</key>").nth(1)?;
    let build = after.split("<string>").nth(1)?.split("</string>").next()?;
    Some(build.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use provable_steps::output::Unplaced;
    use std::collections::BTreeMap;

    /// What a run says to a provable it starts: that one is watched as it is, and one that is
    /// not watched because it was told not to be says that too, or the other would be.
    #[test]
    fn a_run_not_to_be_watched_says_so_to_what_it_starts() {
        let collector = Asked::Collector("/nowhere/s".into());
        let program = Asked::Program("/nowhere/watch".into());
        for here in [false, true] {
            assert_eq!(Asked::said(Some(&collector), here), ["--observe"]);
            assert_eq!(Asked::said(Some(&program), here), ["--observer", "/nowhere/watch"]);
        }
        assert_eq!(Asked::said(None, true), ["--no-observe"]);
        assert!(Asked::said(None, false).is_empty());
    }

    fn lines(text: &str) -> Vec<Result<Line, ()>> {
        text.lines()
            .map(|line| serde_json::from_str(line).map_err(|_| ()))
            .collect()
    }

    /// What a step was seen to do that ran alone, of those times.
    fn attribute(
        lines: &[Result<Line, ()>],
        root: i64,
        started_ms: i64,
        ended_ms: i64,
        places: &Places,
        proven: usize,
    ) -> Observed {
        attributed(lines, root, &alone(started_ms, ended_ms), places, proven, None).0
    }

    fn alone(started_ms: i64, ended_ms: i64) -> Commanded {
        Commanded {
            place: 0,
            leader: None,
            started_ms,
            ended_ms,
        }
    }

    #[test]
    fn a_steps_part_is_what_its_processes_opened_outside_its_own_folders() {
        let said = lines(
            r#"{"kind":"observer","name":"fake","version":"1","ready":true}
{"kind":"fork","at_ms":50,"pid":7,"ppid":1}
{"kind":"open","at_ms":60,"pid":7,"path":"/etc/before","mode":"r"}
{"kind":"fork","at_ms":100,"pid":10,"ppid":1}
{"kind":"exec","at_ms":101,"pid":10,"path":"/nix/store/abc/bin/tool"}
{"kind":"fork","at_ms":110,"pid":11,"ppid":10}
{"kind":"open","at_ms":120,"pid":11,"path":"/scratch/unit/a.txt","mode":"r"}
{"kind":"open","at_ms":121,"pid":11,"path":"/nix/store/abc/lib/x","mode":"r"}
{"kind":"open","at_ms":122,"pid":10,"path":"/dev/null","mode":"w"}
{"kind":"open","at_ms":123,"pid":11,"path":"/etc/hosts","mode":"r"}
{"kind":"open","at_ms":124,"pid":10,"path":"/etc/hosts","mode":"w"}
{"kind":"open","at_ms":125,"pid":11,"path":"/home/someone/.config/tool/token","mode":"r"}
{"kind":"open","at_ms":126,"pid":99,"path":"/etc/another","mode":"r"}
{"kind":"open","at_ms":127,"pid":11,"path":"/etc/absent","mode":"r","ok":false,"errno":2}
{"kind":"open","at_ms":128,"pid":11,"path":"rel/name","mode":"r","resolved":false}
not a line
{"kind":"lost","at_ms":130}
{"kind":"exit","at_ms":140,"pid":10}
{"kind":"fork","at_ms":300,"pid":20,"ppid":1}
{"kind":"open","at_ms":310,"pid":20,"path":"/etc/after","mode":"r"}
"#,
        );
        let own = [PathBuf::from("/scratch/unit"), PathBuf::from("/nix/store")];
        let own = Places {
            own: &own,
            system: &[],
            not_system: &[],
            hidden: None,
        };
        let observed = attribute(&said, 1, 100, 200, &own, 19);
        assert_eq!(observed.system, None);
        assert_eq!((observed.processes, observed.opens, observed.unresolved), (2, 8, 1));
        // Two of its opens were of a path longer than the observer was proven to report
        // whole: the library in the store and the token.
        assert_eq!((observed.proven_path_bytes, observed.longer), (19, 2));
        assert_eq!(
            observed.outside,
            BTreeMap::from([
                ("/etc/absent".to_owned(), 1),
                ("/etc/hosts".to_owned(), 2),
                ("/home/someone".to_owned(), 1)
            ])
        );
        assert_eq!(
            observed.paths,
            [
                // Looked for and not there: make it, and what the step does may change.
                ("/etc/absent".to_owned(), "-".to_owned()),
                ("/etc/hosts".to_owned(), "rw".to_owned()),
                ("/home/someone/.config/tool/token".to_owned(), "r".to_owned())
            ]
        );
        assert!(observed.lost);
        assert_eq!((observed.unread, observed.more), (1, 0));
        // The open that could not be placed is said by what is known of it: the program
        // its process runs, which is the one the process that made it ran, and the path
        // as the kernel gave it.
        assert_eq!(
            observed.unplaced,
            [Unplaced {
                program: "/nix/store/abc/bin/tool".into(),
                path: "rel/name".into(),
                opens: 1,
                failed: 0
            }]
        );
        // Another step's window has its own processes, and nothing was lost in it.
        let after = attribute(&said, 1, 250, 400, &own, 20);
        assert_eq!((after.processes, after.opens, after.lost), (1, 1, false));
        assert_eq!(after.paths, [("/etc/after".to_owned(), "r".to_owned())]);
    }

    /// A run starts a command itself, or a holder that starts it. The step is the command and
    /// what descends from it either way, with another step beside it, and what a holder does
    /// is no step's.
    #[test]
    fn a_step_below_a_holder_is_its_command_and_not_the_holder() {
        let said = lines(
            r#"{"kind":"fork","at_ms":100,"pid":10,"ppid":1}
{"kind":"open","at_ms":101,"pid":10,"path":"/proc/10/fd","mode":"r"}
{"kind":"fork","at_ms":102,"pid":11,"ppid":10}
{"kind":"fork","at_ms":103,"pid":20,"ppid":1}
{"kind":"open","at_ms":104,"pid":20,"path":"/etc/beside","mode":"r"}
{"kind":"fork","at_ms":105,"pid":21,"ppid":20}
{"kind":"open","at_ms":106,"pid":11,"path":"/etc/hosts","mode":"r"}
{"kind":"fork","at_ms":107,"pid":12,"ppid":11}
{"kind":"open","at_ms":108,"pid":12,"path":"/etc/below","mode":"r"}
{"kind":"usage","at_ms":150,"over_ms":50,"cpu_us":3000000,"machine_cpu_us":3000000,"pids":[[10,1000000],[12,2000000]]}
"#,
        );
        let places = Places {
            own: &[],
            system: &[],
            not_system: &[],
            hidden: None,
        };
        let of = |leader| {
            let ran = Commanded {
                leader: Some(leader),
                ..alone(100, 200)
            };
            let (seen, _) = attributed(&said, 1, &ran, &places, 0, None);
            let paths: Vec<String> = seen.paths.into_iter().map(|(path, _)| path).collect();
            (
                seen.processes,
                seen.opens,
                paths,
                seen.used.map(|used| used.cpu_seconds),
            )
        };
        let named = |paths: &[&str]| paths.iter().map(|path| (*path).to_owned()).collect::<Vec<_>>();
        assert_eq!(of(11), (2, 2, named(&["/etc/below", "/etc/hosts"]), Some(2.0)));
        assert_eq!(of(20), (2, 1, named(&["/etc/beside"]), None));
    }

    /// What was dropped is known to have been at some time between two counts: a step that ran
    /// in any part of it may have lost it, and one that ran before or after did not.
    #[test]
    fn a_step_lost_what_was_dropped_in_any_part_of_its_time() {
        let said = lines(
            r#"{"kind":"fork","at_ms":100,"pid":10,"ppid":1}
{"kind":"lost","from_ms":190,"at_ms":210,"records":1}
"#,
        );
        let places = Places {
            own: &[],
            system: &[],
            not_system: &[],
            hidden: None,
        };
        let lost = |from, to| attribute(&said, 1, from, to, &places, 0).lost;
        for (from, to) in [(100, 190), (100, 200), (195, 205), (210, 300), (100, 300)] {
            assert!(lost(from, to), "{from} to {to}");
        }
        for (from, to) in [(100, 189), (211, 300)] {
            assert!(!lost(from, to), "{from} to {to}");
        }
    }

    /// A file asked about and not opened (`look`) is counted apart from the opens and
    /// listed as `s`; one looked for and not there is `-`, or `?` when its path is only the
    /// name as the program asked for it; a `mark` is no event of the step's. A look in the
    /// step's own folders or the system's is counted and not listed.
    #[test]
    fn what_was_asked_about_and_not_opened_is_listed_apart_from_what_was_opened() {
        let said = lines(
            r#"{"kind":"fork","at_ms":100,"pid":10,"ppid":1}
{"kind":"exec","at_ms":101,"pid":10,"path":"/nix/store/abc/bin/build"}
{"kind":"look","at_ms":102,"pid":10,"path":"/etc/tool.conf"}
{"kind":"look","at_ms":103,"pid":10,"path":"/etc/absent.conf","ok":false}
{"kind":"look","at_ms":104,"pid":10,"path":"/etc/through/a-link","ok":false,"as_asked":true}
{"kind":"open","at_ms":105,"pid":10,"path":"/etc/asked.conf","mode":"r","ok":false,"as_asked":true}
{"kind":"open","at_ms":106,"pid":10,"path":"/etc/tool.conf","mode":"r"}
{"kind":"look","at_ms":107,"pid":10,"path":"/scratch/unit/src/main.rs"}
{"kind":"look","at_ms":108,"pid":10,"path":"/usr/share/zoneinfo"}
{"kind":"look","at_ms":109,"pid":10,"path":"rel/name","resolved":false,"ok":false}
{"kind":"look","at_ms":110,"pid":99,"path":"/etc/another"}
{"kind":"look","at_ms":111,"pid":10,"path":"/etc/unseen.conf","as_asked":true}
{"kind":"mark","at_ms":150}
"#,
        );
        let own = [PathBuf::from("/scratch/unit")];
        let places = Places {
            own: &own,
            system: &["/usr"],
            not_system: &[],
            hidden: None,
        };
        let observed = attribute(&said, 1, 100, 200, &places, 400);
        assert_eq!(
            (observed.opens, observed.looks, observed.unresolved, observed.unread),
            (2, 7, 1, 0)
        );
        assert_eq!(
            observed.paths,
            [
                ("/etc/absent.conf".to_owned(), "-".to_owned()),
                ("/etc/asked.conf".to_owned(), "?".to_owned()),
                ("/etc/through/a-link".to_owned(), "?".to_owned()),
                // Asked about, and then read.
                ("/etc/tool.conf".to_owned(), "rs".to_owned()),
                // It may have been there, and may not.
                ("/etc/unseen.conf".to_owned(), "?s".to_owned()),
            ]
        );
        // Only opens are counted by folder, and what the system shipped only by its opens.
        assert_eq!(
            observed.outside,
            BTreeMap::from([("/etc/asked.conf".to_owned(), 1), ("/etc/tool.conf".to_owned(), 1)])
        );
        assert_eq!(observed.system, None);
        assert_eq!(
            observed.unplaced,
            [Unplaced {
                program: "/nix/store/abc/bin/build".into(),
                path: "rel/name".into(),
                opens: 1,
                failed: 1
            }]
        );
    }

    /// What a step's processes opened or asked about in the folder its command worked in
    /// is each path there once, relative to it: read or only opened, there or looked for
    /// and not, and a folder as much as a file. A path that could not be made whole and
    /// may have been there makes it not all of it; one that is whole and elsewhere, or
    /// not whole and plainly elsewhere, does not.
    #[test]
    fn what_a_step_opened_or_asked_about_in_its_working_folder_is_its_read_set() {
        let places = Places {
            own: &[],
            system: &[],
            not_system: &[],
            hidden: None,
        };
        let work = Path::new("/scratch/unit/inputs");
        let within = |more: &str| {
            let said = lines(&format!(
                r#"{{"kind":"fork","at_ms":100,"pid":10,"ppid":1}}
{{"kind":"open","at_ms":101,"pid":10,"path":"/scratch/unit/inputs/src/main.rs","mode":"r"}}
{{"kind":"look","at_ms":102,"pid":10,"path":"/scratch/unit/inputs/src/lib.rs"}}
{{"kind":"look","at_ms":103,"pid":10,"path":"/scratch/unit/inputs/src/lib.rs"}}
{{"kind":"open","at_ms":104,"pid":10,"path":"/scratch/unit/inputs/src","mode":"r"}}
{{"kind":"look","at_ms":105,"pid":10,"path":"/scratch/unit/inputs/absent.toml","ok":false,"as_asked":true}}
{{"kind":"open","at_ms":106,"pid":10,"path":"/scratch/unit/inputs","mode":"r"}}
{{"kind":"open","at_ms":107,"pid":10,"path":"/scratch/unit/inputs-other/x","mode":"r"}}
{{"kind":"open","at_ms":108,"pid":10,"path":"/etc/hosts","mode":"r"}}
{{"kind":"open","at_ms":109,"pid":99,"path":"/scratch/unit/inputs/not_the_steps","mode":"r"}}
{more}
"#
            ));
            attributed(&said, 1, &alone(100, 200), &places, 400, Some(work)).1
        };
        let all = within("");
        assert!(all.whole);
        assert_eq!(
            all.paths.iter().map(String::as_str).collect::<Vec<_>>(),
            ["absent.toml", "src", "src/lib.rs", "src/main.rs"]
        );
        // Not whole, and plainly elsewhere: still all of it.
        let elsewhere =
            within(r#"{"kind":"open","at_ms":110,"pid":10,"path":"/proc/7/uid_map","mode":"r","resolved":false}"#);
        assert!(elsewhere.whole && elsewhere.paths == all.paths);
        // A name relative to a folder that could not be told, or a path cut short inside
        // the folder: it may have been there.
        for unplaced in [
            r#"{"kind":"look","at_ms":110,"pid":10,"path":"src/other.rs","resolved":false}"#,
            r#"{"kind":"open","at_ms":110,"pid":10,"path":"/scratch/unit/inputs/sr","mode":"r","resolved":false}"#,
        ] {
            let cut = within(unplaced);
            assert!(!cut.whole, "{unplaced}");
            assert_eq!(cut.paths, all.paths);
        }
        // Asked for no folder, nothing is gathered.
        let none = attributed(&lines(""), 1, &alone(100, 200), &places, 400, None).1;
        assert!(none.whole && none.paths.is_empty());
    }

    /// Where a system keeps what it shipped apart, a step's opens there are counted by
    /// folder and not listed, and a folder under those that is the machine's own is listed
    /// as any other.
    #[test]
    fn what_the_system_shipped_is_counted_apart_from_what_is_the_machines() {
        let said = lines(
            r#"{"kind":"fork","at_ms":100,"pid":10,"ppid":1}
{"kind":"open","at_ms":101,"pid":10,"path":"/usr/share/locale/en/LC_TIME","mode":"r"}
{"kind":"open","at_ms":102,"pid":10,"path":"/usr/share/locale/en/LC_NUMERIC","mode":"r"}
{"kind":"open","at_ms":103,"pid":10,"path":"/usr/bin/Info.plist","mode":"r","ok":false}
{"kind":"open","at_ms":104,"pid":10,"path":"/usr/local/ssl/openssl.cnf","mode":"r","ok":false}
{"kind":"open","at_ms":105,"pid":10,"path":"/usrlocal/x","mode":"r"}
{"kind":"open","at_ms":106,"pid":10,"path":"/etc/hosts","mode":"r"}
"#,
        );
        let places = Places {
            own: &[],
            system: &["/usr", "/bin"],
            not_system: &["/usr/local"],
            hidden: None,
        };
        let observed = attribute(&said, 1, 100, 200, &places, 400);
        let system = observed.system.unwrap();
        assert_eq!(system.opens, 3);
        assert_eq!(
            system.folders,
            BTreeMap::from([("/usr/bin".to_owned(), 1), ("/usr/share".to_owned(), 2)])
        );
        assert_eq!(
            observed.paths.iter().map(|(path, _)| path.as_str()).collect::<Vec<_>>(),
            ["/etc/hosts", "/usr/local/ssl/openssl.cnf", "/usrlocal/x"]
        );
    }

    /// A read that failed in the folder a step's confinement hid from it was refused: it is
    /// counted as that and is not among what the step reached outside its key, since the
    /// answer is the same whatever the folder holds. A read there that did not fail got
    /// through, and is listed; so is a failed read anywhere else, which only says the file
    /// was not there. With nothing hidden, a failed read in that folder is listed too.
    #[test]
    fn a_read_the_confinement_refused_is_counted_apart_from_what_reached_outside() {
        let said = lines(
            r#"{"kind":"fork","at_ms":100,"pid":10,"ppid":1}
{"kind":"open","at_ms":101,"pid":10,"path":"/home/someone/.settings","mode":"r","ok":false}
{"kind":"look","at_ms":102,"pid":10,"path":"/home/someone/.netrc","ok":false}
{"kind":"open","at_ms":103,"pid":10,"path":"/home/someone/leaked","mode":"r"}
{"kind":"open","at_ms":104,"pid":10,"path":"/home/someone/.cache/own/kept","mode":"r","ok":false}
{"kind":"open","at_ms":105,"pid":10,"path":"/tmp/.tool/config","mode":"r","ok":false}
"#,
        );
        let own = [PathBuf::from("/home/someone/.cache/own")];
        let places = |hidden| Places {
            own: &own,
            system: &[],
            not_system: &[],
            hidden,
        };
        let listed = |observed: &Observed| -> Vec<(String, String)> { observed.paths.clone() };
        let hid = attribute(&said, 1, 100, 200, &places(Some(Path::new("/home/someone"))), 400);
        assert_eq!(hid.refused, 2);
        assert_eq!(
            listed(&hid),
            [
                ("/home/someone/leaked".to_owned(), "r".to_owned()),
                ("/tmp/.tool/config".to_owned(), "-".to_owned())
            ]
        );
        assert_eq!(hid.outside.values().sum::<usize>(), 2);
        let open = attribute(&said, 1, 100, 200, &places(None), 400);
        assert_eq!(open.refused, 0);
        assert_eq!(listed(&open).len(), 4);
    }

    /// What a step used is its own processes' part of each count: of the time as counted,
    /// and of the tree's energy by their part of the tree's time. Another step's processes
    /// and provable's own, in the same second, take theirs; a second in which none of the
    /// step's ran adds nothing, to what was drawn either.
    #[test]
    fn a_steps_energy_is_its_processes_part_of_the_time_the_tree_ran() {
        let said = lines(
            r#"{"kind":"fork","at_ms":50,"pid":7,"ppid":1}
{"kind":"fork","at_ms":100,"pid":10,"ppid":1}
{"kind":"fork","at_ms":110,"pid":11,"ppid":10}
{"kind":"usage","at_ms":150,"over_ms":100,"cpu_us":4000000,"machine_cpu_us":9000000,"energy_uj":8000000,"cores_uj":20000000,"package_uj":50000000,"pids":[[7,1000000],[10,2000000],[11,1000000]]}
{"kind":"usage","at_ms":160,"over_ms":10,"cpu_us":500000,"machine_cpu_us":500000,"energy_uj":900000,"cores_uj":900000,"pids":[[1,500000]]}
{"kind":"usage","at_ms":205,"over_ms":45,"cpu_us":1000000,"machine_cpu_us":2000000,"energy_uj":3000000,"cores_uj":4000000,"pids":[[1,500000],[11,500000]]}
"#,
        );
        let places = Places {
            own: &[],
            system: &[],
            not_system: &[],
            hidden: None,
        };
        let used = attribute(&said, 1, 100, 200, &places, 400).used.unwrap();
        // 3 of the 4 s and 6 of the 8 J; nothing; half of 1 s and of 3 J.
        assert_eq!((used.cpu_seconds, used.machine_cpu_seconds), (3.5, 11.0));
        assert_eq!((used.energy_joules, used.drawn_joules), (Some(7.5), Some(24.0)));
        // Where nothing counts energy, the time is said and no energy is.
        let said = lines(
            r#"{"kind":"fork","at_ms":100,"pid":10,"ppid":1}
{"kind":"usage","at_ms":150,"cpu_us":1000000,"machine_cpu_us":2000000,"pids":[[10,1000000]]}
"#,
        );
        let used = attribute(&said, 1, 100, 200, &places, 400).used.unwrap();
        assert_eq!(
            (used.cpu_seconds, used.energy_joules, used.drawn_joules),
            (1.0, None, None)
        );
    }

    /// What a step sent and received is what its own processes did, whoever else's bytes
    /// the same count holds, and in a stretch in which none of them ran long enough to say.
    #[test]
    fn a_steps_bytes_are_its_own_processes() {
        let said = lines(
            r#"{"kind":"fork","at_ms":50,"pid":7,"ppid":1}
{"kind":"fork","at_ms":100,"pid":10,"ppid":1}
{"kind":"fork","at_ms":110,"pid":11,"ppid":10}
{"kind":"usage","at_ms":150,"cpu_us":3000,"machine_cpu_us":4000,"pids":[[7,1000],[10,2000]],"network":[[7,900,90],[10,500,20],[11,0,7]]}
{"kind":"usage","at_ms":160,"cpu_us":1000,"machine_cpu_us":4000,"pids":[[7,1000]],"network":[[1,8,8],[11,1000,1]]}
"#,
        );
        let places = Places {
            own: &[],
            system: &[],
            not_system: &[],
            hidden: None,
        };
        let used = attribute(&said, 1, 100, 200, &places, 400).used.unwrap();
        assert_eq!((used.received_bytes, used.sent_bytes), (Some(1_500), Some(28)));
        assert_eq!((used.cpu_seconds, used.machine_cpu_seconds), (0.002, 0.004));
    }

    /// A count is asked for at once, and asking for counts does not put a renewal off.
    #[test]
    fn a_count_is_asked_for_at_once_and_the_lease_is_renewed_all_the_same() {
        let (mut read, write) = std::io::pipe().unwrap();
        let lease = Lease::keep(write, Duration::from_millis(50));
        let began = Instant::now();
        while began.elapsed() < Duration::from_millis(300) {
            lease.count();
            std::thread::sleep(Duration::from_millis(10));
        }
        drop(lease);
        let mut said = String::new();
        std::io::Read::read_to_string(&mut read, &mut said).unwrap();
        assert!(said.starts_with("{\"count\":true}\n"), "{said}");
        assert!(said.contains("{\"renew\":true}\n"), "{said}");
    }

    /// A run does many thousands of things, and its lines come cut anywhere: each is read
    /// once, when it is whole.
    #[test]
    fn each_line_is_read_once_and_a_part_of_one_is_left_until_it_is_whole() {
        let mark = |at_ms: i64| format!("{{\"kind\":\"mark\",\"at_ms\":{at_ms}}}\n");
        let all: String = (1..=40).map(mark).collect();
        for size in [1, 7, mark(1).len(), all.len()] {
            let mut reader = Reader {
                reading: Arc::new(Reading::of(1, Path::new("/probe"))),
                part: vec![],
            };
            for (piece, sent) in all.as_bytes().chunks(size).zip(1..) {
                reader.take(piece);
                let whole = all[..(sent * size).min(all.len())].matches('\n').count();
                let read = reader.reading.read();
                assert_eq!(read.seen.place(), whole as u64, "in pieces of {size}");
                assert!(whole == 0 || read.seen.latest_ms == whole as i64, "in pieces of {size}");
            }
            assert_eq!(reader.reading.read().first, Some(Ok(Line::Mark { at_ms: 1 })));
        }
    }

    /// A line says the same however it is written: what is read on its own because it is one
    /// of very many, when it starts as provable's collector writes it, and what is not.
    #[test]
    fn an_open_or_a_look_says_the_same_however_its_line_is_written() {
        for (kind, rest) in [
            ("open", r#""at_ms":5,"pid":7,"path":"/etc/a","mode":"rw""#),
            (
                "open",
                r#""at_ms":5,"pid":7,"path":"a \"b\" \\ \n","mode":"r","ok":false,"errno":2,"as_asked":true"#,
            ),
            ("look", r#""at_ms":5,"pid":7,"path":"/etc/a","resolved":false"#),
            ("look", r#""at_ms":5,"pid":7,"path":"/etc/\u00e9","ok":false"#),
        ] {
            let first = format!("{{\"kind\":\"{kind}\",{rest}}}\n");
            let last = format!("{{{rest},\"kind\":\"{kind}\"}}\n");
            assert_eq!(Reached::read(last.as_bytes()), None);
            let line: Line = serde_json::from_str(&last).unwrap();
            assert_eq!(Reached::read(first.as_bytes()), Reached::of(&line), "{first}");
            assert!(Reached::of(&line).is_some());
        }
    }

    /// A lease is renewed for as long as it is held, by a line on its pipe each time, and
    /// its pipe closes when it is let go.
    #[test]
    fn a_lease_is_renewed_while_it_is_held_and_closed_when_let_go() {
        struct Pipe(std::sync::mpsc::Sender<Vec<u8>>);
        impl std::io::Write for Pipe {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.send(bytes.to_vec()).map_err(std::io::Error::other)?;
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (pipe, read) = std::sync::mpsc::channel();
        let lease = Lease::keep(Pipe(pipe), Duration::from_millis(10));
        for _ in 0..3 {
            let line = read.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(line, b"{\"renew\":true}\n");
        }
        drop(lease);
        // Whatever was written before it was let go, and then the end of the pipe.
        while read.recv_timeout(Duration::from_secs(10)).is_ok() {}
        assert_eq!(read.try_recv(), Err(std::sync::mpsc::TryRecvError::Disconnected));
    }
}
