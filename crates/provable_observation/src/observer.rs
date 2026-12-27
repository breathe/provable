//! An observer of what a run's processes do: something with the privilege to watch the
//! kernel, which a run asks to watch it and reads from.
//!
//! The provable that runs a check has no such privilege. `provable prove --observe` asks
//! the machine's collector, a service with that one privilege and nothing else to do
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

use provable_steps::output::{Observed, System, Unplaced, Used};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// How long an observer has to say it is ready.
const READY: Duration = Duration::from_secs(10);
/// How long a step waits for the observer to have written up to the step's end.
const CATCH_UP: Duration = Duration::from_secs(2);
/// How long an observer has to write its last line and exit once its lease closes.
const LAST: Duration = Duration::from_secs(5);
/// How often a run renews its lease on its observer.
const RENEW: Duration = Duration::from_secs(60);

/// The waits between looks at what an observer wrote. Every step waits for its observer,
/// which mostly answers within a few milliseconds, so the first waits are short. One that
/// takes longer is looked at less often.
struct Looks {
    next: Duration,
}

impl Looks {
    const LONGEST: Duration = Duration::from_millis(20);

    fn begin() -> Looks {
        Looks {
            next: Duration::from_millis(1),
        }
    }

    fn wait(&mut self) {
        std::thread::sleep(self.next);
        self.next = (self.next * 2).min(Looks::LONGEST);
    }
}

/// The largest an observer's file is kept past its run: 1 MiB.
pub const KEPT_BYTES: u64 = 1 << 20;
/// The most paths one step's record lists.
pub const PATH_LIMIT: usize = 200;

fn yes() -> bool {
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
    /// The machine's collector, which listens on this socket (`--observe`).
    Collector(PathBuf),
    /// A program of the machine's own (`--observer PROGRAM`).
    Program(PathBuf),
}

impl Asked {
    /// This machine's collector, when it has one: what asks for a watch without being told
    /// to asks only then. Whether it answers is found by asking it.
    pub fn collector_here() -> Option<Asked> {
        let socket = Path::new(provable_observe::SOCKET);
        socket.exists().then(|| Asked::Collector(socket.into()))
    }

    /// The words that ask the same of another provable, for a command that starts one to do
    /// its work.
    pub fn words(&self) -> Vec<String> {
        match self {
            Asked::Collector(_) => vec!["--observe".into()],
            Asked::Program(program) => vec!["--observer".into(), program.display().to_string()],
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

/// What writes an observer's lines to the run's file: the program started, or this
/// process's own thread that hands on what the collector answers.
enum Writer {
    Program(Child),
    Asking(Option<std::thread::JoinHandle<Result<(), String>>>),
}

impl Writer {
    /// How it ended, once it has: nothing more will be written.
    fn ended(&mut self) -> Option<String> {
        match self {
            Writer::Program(child) => child
                .try_wait()
                .ok()
                .flatten()
                .map(|status| format!("it ended ({status})")),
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
        if let Writer::Program(child) = self {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The run's end of a lease's pipe.
type Pipe = Box<dyn std::io::Write + Send>;

impl Asked {
    /// Have the descendants of this process watched, with what is seen written to `out`.
    /// `under` are the run's own folders.
    fn begin(&self, out: &Path, under: Vec<PathBuf>) -> Result<(Writer, Pipe), String> {
        match self {
            Asked::Program(program) => {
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
                Ok((Writer::Program(child), Box::new(pipe)))
            }
            Asked::Collector(socket) => {
                let asked = provable_observe::ask::Asked {
                    root: std::process::id(),
                    out: out.to_owned(),
                    under,
                    socket: socket.clone(),
                    usage: true,
                };
                let (lease, pipe) = std::io::pipe().map_err(|error| format!("a pipe: {error}"))?;
                let asking = std::thread::spawn(move || provable_observe::ask::run(&asked, lease));
                Ok((Writer::Asking(Some(asking)), Box::new(pipe)))
            }
        }
    }
}

/// A step's command, as an observer's lines are read for it.
#[derive(Debug, Clone, Copy)]
pub struct Commanded {
    /// Where the observer wrote as the step started ([`Observer::place`]).
    pub place: u64,
    /// The process the command was. None where the step ran with none beside it, and every
    /// process this one started meanwhile is the step's.
    pub leader: Option<i64>,
    pub started_ms: i64,
    pub ended_ms: i64,
}

#[cfg(test)]
impl Commanded {
    fn alone(started_ms: i64, ended_ms: i64) -> Commanded {
        Commanded {
            place: 0,
            leader: None,
            started_ms,
            ended_ms,
        }
    }
}

/// An observer that watches a run.
pub struct Observer {
    writer: Writer,
    lease: Option<Lease>,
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
        fs::write(&out, "").map_err(|error| format!("{}: {error}", out.display()))?;
        let began = Instant::now();
        let under = under
            .iter()
            .filter_map(|folder| fs::canonicalize(folder).ok())
            .collect();
        let (mut writer, pipe) = asked.begin(&out, under)?;
        let mut ended = None;
        let mut looks = Looks::begin();
        let said = loop {
            let first = fs::read_to_string(&out).unwrap_or_default();
            if let Some(line) = first.lines().next().filter(|_| first.contains('\n')) {
                break serde_json::from_str::<Line>(line)
                    .map_err(|error| format!("its first line is not one: {error}"));
            }
            // One that has ended has written all it will, and the file is read once more after.
            if let Some(how) = ended.take() {
                break Err(format!("{how} before it said it was ready"));
            }
            ended = writer.ended();
            if ended.is_some() {
                continue;
            }
            if began.elapsed() > READY {
                break Err(format!("it had not said it was ready after {} s", READY.as_secs()));
            }
            looks.wait();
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
            }) => match proven(&out) {
                Ok(proven_path_bytes) => Ok(Observer {
                    writer,
                    lease: Some(Lease::keep(pipe, RENEW)),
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

    /// Where in the observer's file it writes now: a step that has not started yet is read
    /// from here, and what came before is not read again for it. It is the start of the last
    /// line, so that one which says the observer has stopped is found by each step after it.
    pub fn place(&self) -> u64 {
        last_line(&self.out).unwrap_or(0)
    }

    /// What was observed of the step whose command was `ran`, by what was written from then
    /// on: the opens of the process this one started for it and of every one descended from
    /// that, with those under none of `own` (the step's folders, the store) listed. With no
    /// leader, of every process this one started while it ran.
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
        // The observer writes as things happen, a little behind: the step is read once it
        // has written something later than the step's end, or has had long enough to.
        let began = Instant::now();
        // What the step used is counted now, and not at the observer's next second: the
        // count that says it is the first made after the step's end.
        if let (Some(_), Some(lease)) = (&self.counts, &self.lease) {
            lease.count();
        }
        let mut written = Written::from(ran.place);
        let mut looks = Looks::begin();
        let mut counted = self.counts.is_none();
        // Whether a line is of something later than the step's end.
        let mut later = false;
        let behind = loop {
            let seen = written.lines.len();
            written.read(&self.out);
            for line in &written.lines[seen..] {
                counted |= matches!(line, Ok(Line::Usage { at_ms, .. }) if *at_ms >= ran.ended_ms);
                later |= match line {
                    Ok(
                        Line::Fork { at_ms, .. }
                        | Line::Open { at_ms, .. }
                        | Line::Look { at_ms, .. }
                        | Line::Lost { at_ms, .. }
                        | Line::Mark { at_ms },
                    ) => *at_ms > ran.ended_ms,
                    Ok(Line::Observed { .. }) => true,
                    _ => false,
                };
            }
            if let Some(ended) = written.lines[seen..].iter().find_map(|line| match line {
                Ok(Line::Observed { ended }) => Some(ended.clone()),
                _ => None,
            }) {
                return Err(format!(
                    "the observer stopped watching before the step's end ({}), while the run still held its lease",
                    ended.unwrap_or_else(|| "it did not say why".into())
                ));
            }
            if (later && counted) || began.elapsed() > CATCH_UP {
                break !later;
            }
            looks.wait();
        };
        let lines = written.lines;
        let places = Places {
            own,
            system: SYSTEM,
            not_system: NOT_SYSTEM,
            hidden,
        };
        let (mut observed, within) = attributed(
            &lines,
            i64::from(std::process::id()),
            ran,
            &places,
            self.proven_path_bytes,
            inputs,
        );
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
        let mut looks = Looks::begin();
        while self.writer.ended().is_none() {
            if began.elapsed() > LAST {
                self.writer.stop();
                break;
            }
            looks.wait();
        }
        let mut written = Written::from(self.place());
        written.read(&self.out);
        let said_its_last = matches!(written.lines.last(), Some(Ok(Line::Observed { .. })));
        // Each step holds its part. Every event of a run can be large, and is the run's
        // alone: past the limit it is removed with the run's end, so none accrues per run.
        if fs::metadata(&self.out).is_ok_and(|file| file.len() > KEPT_BYTES) {
            let _ = fs::remove_file(&self.out);
        }
        said_its_last
    }
}

/// The name of the file a run opens to prove its observer: as long as a file's name may
/// be on the systems provable runs on, so that the whole path is longer than any a step
/// is likely to open.
pub fn probe_name() -> String {
    format!("probe_{}", "p".repeat(234))
}

/// Prove the observer that writes to `out` before any step relies on it: open a file with
/// a long path beside `out` and look for that open, by this process, with the path whole.
/// A kernel's trace may cut a long path short, and an observer that passes a cut path on
/// would have a step's files listed under names that are not theirs. The length of the
/// path it reported whole, or why the run is not observed.
fn proven(out: &Path) -> Result<usize, String> {
    let probe = out.with_file_name(probe_name());
    let path = probe.to_string_lossy().into_owned();
    fs::write(&probe, "").map_err(|error| format!("{path}: {error}"))?;
    // Held open until the observer has said its part: one that has to ask the system for
    // the path of an open file can then do so, and what is tested is the observer and not
    // how soon it looked.
    let opened = fs::File::open(&probe);
    let root = i64::from(std::process::id());
    let began = Instant::now();
    let mut written = Written::from(0);
    let mut looks = Looks::begin();
    // The nearest thing it said of this process: the open itself, or one of a path that
    // starts as the probe's does and is not it.
    let mut near: Option<(String, bool)> = None;
    let found = loop {
        written.read(out);
        for line in written.lines.drain(..) {
            if let Ok(Line::Open {
                pid,
                path: said,
                resolved,
                ..
            }) = line
                && pid == root
                && (said == path || said.contains("/probe_p"))
            {
                let whole = said == path && resolved;
                if whole || near.is_none() {
                    near = Some((said, whole));
                }
            }
        }
        match near {
            Some((_, true)) => break Ok(path.len()),
            _ if began.elapsed() > CATCH_UP => break Err(near),
            _ => looks.wait(),
        }
    };
    let _ = fs::remove_file(&probe);
    opened.map_err(|error| format!("{path}: {error}"))?;
    found.map_err(|near| match near {
        Some((said, _)) => format!(
            "it did not report a path of {} bytes whole: this process opened {path} and it wrote {said} ({} bytes)",
            path.len(),
            said.len()
        ),
        None => format!(
            "it did not report an open this process made, of a path of {} bytes, within {} s",
            path.len(),
            CATCH_UP.as_secs()
        ),
    })
}

/// What has been read of the observer's file: each look reads only what was written since
/// the one before it.
struct Written {
    /// Each whole line, read or not.
    lines: Vec<Result<Line, ()>>,
    /// Where the last whole line ends: the next look begins there.
    to: u64,
}

impl Written {
    /// Nothing yet, to be read from the byte `from`, which is the start of a line.
    fn from(from: u64) -> Written {
        Written {
            lines: vec![],
            to: from,
        }
    }

    /// Add the whole lines written since. A line that is not yet whole is left for the next
    /// look.
    fn read(&mut self, out: &Path) {
        use std::io::{Read, Seek, SeekFrom};
        let mut bytes = vec![];
        let _ = fs::File::open(out).and_then(|mut file| {
            file.seek(SeekFrom::Start(self.to))?;
            file.read_to_end(&mut bytes)
        });
        let whole = bytes.iter().rposition(|byte| *byte == b'\n').map_or(0, |end| end + 1);
        for line in bytes[..whole].split_inclusive(|byte| *byte == b'\n') {
            self.to += line.len() as u64;
            self.lines.push(serde_json::from_slice(line).map_err(|_| ()));
        }
    }
}

/// Where the last whole line of the file `out` starts. None when there is none, or it
/// cannot be read.
fn last_line(out: &Path) -> Option<u64> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(out).ok()?;
    let mut from = file.metadata().ok()?.len();
    // The end of the file, from further back until it holds the line's start: a line may be
    // longer than any one look.
    let mut end: Vec<u8> = vec![];
    while from > 0 {
        let mut part = vec![0; usize::try_from(from.min(64 * 1024)).expect("fits")];
        from -= part.len() as u64;
        file.seek(SeekFrom::Start(from)).ok()?;
        file.read_exact(&mut part).ok()?;
        end.splice(..0, part);
        let whole = end.iter().rposition(|byte| *byte == b'\n');
        if let Some(before) = whole.and_then(|whole| end[..whole].iter().rposition(|byte| *byte == b'\n')) {
            return Some(from + before as u64 + 1);
        }
    }
    end.contains(&b'\n').then_some(0)
}

/// The folder a path is counted under: its first two parts.
fn folder(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).take(2).collect();
    format!("/{}", parts.join("/"))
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

/// How a path that was looked for and not there is listed: `-`, or `?` when the path is
/// only the name as the program asked for it, links along it not followed, so that the
/// file meant may be another.
fn absent(as_asked: bool) -> char {
    match as_asked {
        true => '?',
        false => '-',
    }
}

/// Where a step's opens are placed: its `own` folders, and the system's.
pub struct Places<'a> {
    pub own: &'a [PathBuf],
    pub system: &'a [&'a str],
    pub not_system: &'a [&'a str],
    /// The folder the step's confinement hid from it, when it hid one: a read there that
    /// failed was refused, whatever the folder holds.
    pub hidden: Option<&'a Path>,
}

/// What a step's processes opened or asked about inside one folder, the one its command
/// works in: each path once, relative to the folder. And whether that is all of it: not
/// when one of the step's opens or looks could not be placed and may have been there (a
/// path the observer could not make whole, unless it is an absolute path elsewhere).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Within {
    pub paths: BTreeSet<String>,
    pub whole: bool,
}

/// What `processes` used, from the counts in `lines`: their part of what the tree used is
/// their part of the time it ran. A stretch in which none of them ran is none of theirs.
/// It is asked once all of the step's processes are known, since a count may hold one whose
/// start is written after it. None when no count holds any of them.
fn used_by(lines: &[Result<Line, ()>], processes: &BTreeSet<i64>) -> Option<Used> {
    let add = |sum: &mut Option<f64>, microjoules: f64| *sum = Some(sum.unwrap_or(0.0) + microjoules / 1e6);
    let mut all: Option<Used> = None;
    for line in lines.iter().flatten() {
        let Line::Usage {
            cpu_us,
            machine_cpu_us,
            energy_uj,
            cores_uj,
            package_uj,
            pids,
            network,
            ..
        } = line
        else {
            continue;
        };
        // What was sent and received is each process's own, and nothing is divided.
        for (_, received, sent) in network.iter().filter(|(pid, ..)| processes.contains(pid)) {
            let used = all.get_or_insert_default();
            *used.received_bytes.get_or_insert(0) += received;
            *used.sent_bytes.get_or_insert(0) += sent;
        }
        let own: u64 = pids
            .iter()
            .filter(|(pid, _)| processes.contains(pid))
            .map(|(_, ran)| ran)
            .sum();
        if own == 0 {
            continue;
        }
        // The tree's time as it is counted by processor, or by process: the two are read
        // one after the other, and a part is never more than the whole.
        let tree = pids.iter().map(|(_, ran)| ran).sum::<u64>().max(*cpu_us);
        let used = all.get_or_insert_default();
        used.cpu_seconds += own as f64 / 1e6;
        used.machine_cpu_seconds += *machine_cpu_us as f64 / 1e6;
        if let Some(energy) = energy_uj {
            add(&mut used.energy_joules, *energy as f64 * own as f64 / tree as f64);
        }
        if let Some(drawn) = cores_uj.or(*package_uj) {
            add(&mut used.drawn_joules, drawn as f64);
        }
    }
    all
}

/// [`attributed`], of a step whose reads of its inputs are not asked about.
#[cfg(test)]
fn attribute(
    lines: &[Result<Line, ()>],
    root: i64,
    started_ms: i64,
    ended_ms: i64,
    places: &Places,
    proven: usize,
) -> Observed {
    attributed(
        lines,
        root,
        &Commanded::alone(started_ms, ended_ms),
        places,
        proven,
        None,
    )
    .0
}

/// A step's part of `lines`: the process `root` started for its command, or with no leader
/// each it started while that `ran`; those descended from them; their opens, and of those
/// the ones under none of the step's own folders and not a device; those in the system's
/// folders counted apart. And
/// what the step's processes opened or asked about inside `inputs`, the folder its command
/// works in, when one is given.
pub fn attributed(
    lines: &[Result<Line, ()>],
    root: i64,
    ran: &Commanded,
    places: &Places,
    proven: usize,
    inputs: Option<&Path>,
) -> (Observed, Within) {
    let Commanded {
        leader,
        started_ms,
        ended_ms,
        ..
    } = *ran;
    let mut within = Within {
        paths: BTreeSet::new(),
        whole: true,
    };
    // An open or a look of the step's, placed inside the folder its command works in, or
    // said to be one that may have been and cannot be told. One whose outcome was not seen
    // (`unseen`) may have been found through a link, and what it led to is not told either.
    let mut placed = |path: &str, resolved: bool, unseen: bool| {
        let Some(inputs) = inputs else { return };
        if unseen && Path::new(path).starts_with(inputs) {
            within.whole = false;
        }
        match (resolved, Path::new(path).strip_prefix(inputs)) {
            (true, Ok(inside)) => {
                if let Some(inside) = inside.to_str().filter(|inside| !inside.is_empty()) {
                    within.paths.insert(inside.to_owned());
                }
            }
            (true, Err(_)) => {}
            // Not whole: an absolute path that is elsewhere is not here; anything else may be.
            (false, _) => {
                if !path.starts_with('/') || Path::new(path).starts_with(inputs) {
                    within.whole = false;
                }
            }
        }
    };
    let own = places.own;
    let of_system = |path: &str| {
        let under = |folders: &[&str]| folders.iter().any(|folder| Path::new(path).starts_with(folder));
        under(places.system) && !under(places.not_system)
    };
    // In the folder confinement hid from the step: a read there that failed was refused.
    let refused = |path: &str| places.hidden.is_some_and(|hidden| Path::new(path).starts_with(hidden));
    let mut observed = Observed {
        proven_path_bytes: proven,
        ..Observed::default()
    };
    let mut processes: BTreeSet<i64> = BTreeSet::new();
    let mut paths: BTreeMap<String, BTreeSet<char>> = BTreeMap::new();
    // What each of the step's processes runs, as the observer said it: a new process runs
    // what the one that made it does, until it runs something else.
    let mut programs: BTreeMap<i64, String> = BTreeMap::new();
    let mut unplaced: BTreeMap<(String, String), (usize, usize)> = BTreeMap::new();
    for line in lines {
        let Ok(line) = line else {
            observed.unread += 1;
            continue;
        };
        match line {
            Line::Fork {
                at_ms,
                pid,
                ppid,
                adopted,
            } => {
                let within = (started_ms..=ended_ms).contains(at_ms);
                let leads = *ppid == root && within && leader.is_none_or(|leader| leader == *pid);
                if leads || processes.contains(ppid) {
                    processes.insert(*pid);
                    if let Some(program) = programs.get(ppid).cloned() {
                        programs.insert(*pid, program);
                    }
                } else if adopted.is_some() && within && leader.is_none() {
                    // One the system started, which the observer follows because its
                    // program is in a folder of the run's: the step's, since one step's
                    // command runs at a time with an observer that does so.
                    processes.insert(*pid);
                    observed.adopted += 1;
                } else if leader.is_some() {
                    // The number of one that ended, given to a process of something else.
                    processes.remove(pid);
                }
            }
            Line::Open {
                pid,
                path,
                mode,
                ok,
                resolved,
                as_asked,
                ..
            } if processes.contains(pid) => {
                placed(path, *resolved, *ok && *as_asked);
                observed.opens += 1;
                if path.len() > proven {
                    observed.longer += 1;
                }
                // A path the observer could not make whole is under no folder that can be
                // told: counted, and not placed.
                if !resolved {
                    observed.unresolved += 1;
                    let kind = (programs.get(pid).cloned().unwrap_or_default(), path.clone());
                    let (opens, failed) = unplaced.entry(kind).or_default();
                    *opens += 1;
                    *failed += usize::from(!ok);
                    continue;
                }
                let of_its_own = own.iter().any(|own| Path::new(path).starts_with(own))
                    || path == "/dev"
                    || path.starts_with("/dev/");
                if of_its_own {
                    continue;
                }
                // What the system shipped is the same wherever that system is: counted
                // by folder under the system's build, and not listed file by file.
                if of_system(path) {
                    let system = observed.system.get_or_insert_with(System::default);
                    system.opens += 1;
                    *system.folders.entry(folder(path)).or_default() += 1;
                    continue;
                }
                if !ok && refused(path) {
                    observed.refused += 1;
                    continue;
                }
                *observed.outside.entry(folder(path)).or_default() += 1;
                // One that was looked for and not there is listed as that (`-`): make the
                // file and what the step does may change, as with one it read.
                // One whose outcome was not seen may be either, and is listed as both.
                let listed = paths.entry(path.clone()).or_default();
                if *ok {
                    listed.extend(mode.chars().filter(|c| "rw".contains(*c)));
                }
                if !ok || *as_asked {
                    listed.insert(absent(*as_asked));
                }
            }
            // A file asked about and not opened. Listed as an open is, where it is outside
            // the step's own folders and not the system's: `s` for one that was there, and
            // as a failed open for one that was not. Counted apart from the opens.
            Line::Look {
                pid,
                path,
                ok,
                resolved,
                as_asked,
                ..
            } if processes.contains(pid) => {
                placed(path, *resolved, *ok && *as_asked);
                observed.looks += 1;
                if !resolved {
                    observed.unresolved += 1;
                    let kind = (programs.get(pid).cloned().unwrap_or_default(), path.clone());
                    let (asked, failed) = unplaced.entry(kind).or_default();
                    *asked += 1;
                    *failed += usize::from(!ok);
                    continue;
                }
                let of_its_own = own.iter().any(|own| Path::new(path).starts_with(own))
                    || path == "/dev"
                    || path.starts_with("/dev/");
                if of_its_own || of_system(path) {
                    continue;
                }
                if !ok && refused(path) {
                    observed.refused += 1;
                    continue;
                }
                let listed = paths.entry(path.clone()).or_default();
                if *ok {
                    listed.insert('s');
                }
                if !ok || *as_asked {
                    listed.insert(absent(*as_asked));
                }
            }
            Line::Exec { pid, path } if processes.contains(pid) && !path.is_empty() => {
                programs.insert(*pid, path.clone());
            }
            Line::Lost { at_ms, from_ms } if from_ms.unwrap_or(*at_ms) <= ended_ms && started_ms <= *at_ms => {
                observed.lost = true;
            }
            _ => {}
        }
    }
    observed.processes = processes.len();
    observed.used = used_by(lines, &processes);
    let mut kinds: Vec<Unplaced> = unplaced
        .into_iter()
        .map(|((program, path), (opens, failed))| Unplaced {
            program,
            path,
            opens,
            failed,
        })
        .collect();
    // The most frequent first; the order of the map (program, then path) among equals.
    kinds.sort_by_key(|kind| std::cmp::Reverse(kind.opens));
    observed.unplaced_more = kinds.len().saturating_sub(UNPLACED_LIMIT);
    kinds.truncate(UNPLACED_LIMIT);
    observed.unplaced = kinds;
    observed.more = paths.len().saturating_sub(PATH_LIMIT);
    observed.paths = paths
        .into_iter()
        .take(PATH_LIMIT)
        .map(|(path, modes)| (path, modes.into_iter().collect()))
        .collect();
    (observed, within)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<Result<Line, ()>> {
        text.lines()
            .map(|line| serde_json::from_str(line).map_err(|_| ()))
            .collect()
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
            attributed(&said, 1, &Commanded::alone(100, 200), &places, 400, Some(work)).1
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
        let none = attributed(&lines(""), 1, &Commanded::alone(100, 200), &places, 400, None).1;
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

    /// Every step waits for its observer, and a step may open many thousands of files: what
    /// one look read, the next does not read again.
    #[test]
    fn each_line_is_read_once_and_a_part_of_one_is_left_until_it_is_whole() {
        let folder = std::env::temp_dir().join(format!("read-once-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let out = folder.join("observed.jsonl");
        let mark = |at_ms: i64| format!("{{\"kind\":\"mark\",\"at_ms\":{at_ms}}}\n");
        let all: String = (1..=40).map(mark).collect();
        // However the lines come to be in the file: whole, or cut anywhere.
        for size in [1, 7, mark(1).len(), all.len()] {
            fs::write(&out, "").unwrap();
            let mut written = Written::from(0);
            for piece in all.as_bytes().chunks(size) {
                let mut file = fs::File::options().append(true).open(&out).unwrap();
                std::io::Write::write_all(&mut file, piece).unwrap();
                written.read(&out);
            }
            let expected: Vec<Result<Line, ()>> = (1..=40).map(|at_ms| Ok(Line::Mark { at_ms })).collect();
            assert_eq!(written.lines, expected, "in pieces of {size}");
            assert_eq!(written.to, all.len() as u64);
        }
        fs::remove_dir_all(&folder).unwrap();
    }

    /// A step is read from the last whole line written before it: that line and all after it,
    /// however long a line is, and whether or not one is being written.
    #[test]
    fn a_step_is_read_from_the_last_whole_line_before_it() {
        let folder = std::env::temp_dir().join(format!("last-line-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let out = folder.join("observed.jsonl");
        assert_eq!(last_line(&out), None);
        let long = "a".repeat(200_000);
        for (text, last) in [
            ("", None),
            ("no end", None),
            ("one\n", Some("one\n")),
            ("one\ntwo\n", Some("two\n")),
            ("one\ntwo\npart", Some("two\npart")),
            (&format!("one\n{long}\n"), Some(&*format!("{long}\n"))),
            (&format!("one\ntwo\n{long}"), Some(&*format!("two\n{long}"))),
        ] {
            fs::write(&out, text).unwrap();
            let from = last_line(&out).map(|from| &text[from as usize..]);
            assert!(from == last, "of {} bytes", text.len());
        }
        fs::remove_dir_all(&folder).unwrap();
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
