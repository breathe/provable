//! What an observer has said of a run's processes, read as it comes.
//!
//! A run's processes may do many millions of things, most of them over and over: a test
//! suite asks about the same files in every process it starts. So each line is read once,
//! when it is written, and what is kept is counts: for each process the run itself started,
//! with all that descend from it, each path once with how it was reached and how often. What
//! a run holds therefore grows with how many different files its steps reach and not with
//! how often, and a step that ends finds its part read already.

use crate::observer::{Line, PATH_LIMIT, UNPLACED_LIMIT, yes};
use provable_steps::output::{Observed, System, Unplaced, Used};
use serde::Deserialize;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// An open, or a look at what was not opened, as a line says it. They are nearly all that an
/// observer writes, so they are read on their own, with nothing copied out of the line.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Reached<'a> {
    kind: &'a str,
    pub at_ms: i64,
    pub pid: i64,
    #[serde(borrow)]
    pub path: Cow<'a, str>,
    #[serde(default, borrow)]
    mode: Cow<'a, str>,
    #[serde(default = "yes")]
    ok: bool,
    #[serde(default = "yes")]
    pub resolved: bool,
    #[serde(default)]
    as_asked: bool,
}

impl Reached<'_> {
    /// What the line's bytes say, when they start as a line of one of these does.
    pub fn read(line: &[u8]) -> Option<Reached<'_>> {
        [br#"{"kind":"open""#, br#"{"kind":"look""#]
            .into_iter()
            .any(|start| line.starts_with(start))
            .then(|| serde_json::from_slice(line).ok())?
    }

    pub fn of(line: &Line) -> Option<Reached<'_>> {
        match line {
            Line::Open {
                at_ms,
                pid,
                path,
                mode,
                ok,
                resolved,
                as_asked,
            } => Some(Reached {
                kind: "open",
                at_ms: *at_ms,
                pid: *pid,
                path: path.into(),
                mode: mode.into(),
                ok: *ok,
                resolved: *resolved,
                as_asked: *as_asked,
            }),
            Line::Look {
                at_ms,
                pid,
                path,
                ok,
                resolved,
                as_asked,
            } => Some(Reached {
                kind: "look",
                at_ms: *at_ms,
                pid: *pid,
                path: path.into(),
                mode: "".into(),
                ok: *ok,
                resolved: *resolved,
                as_asked: *as_asked,
            }),
            _ => None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.kind == "open"
    }
}

/// How a process reached a path. `program` is what it ran, for a path the observer could not
/// make whole, which is told by that; none for one that is whole.
#[derive(Debug, Clone, PartialEq, Eq)]
struct How {
    /// Whether it was the tree's top that did, which may be a command's holder and no part
    /// of the command.
    top: bool,
    look: bool,
    read: bool,
    write: bool,
    ok: bool,
    as_asked: bool,
    program: Option<Arc<str>>,
}

/// A process the run itself started, or one the system started that the observer follows,
/// with those that descend from it: what they reached, and how often in each way.
#[derive(Debug, Default)]
struct Tree {
    top: i64,
    /// The first process the top made: the command, where the top is its holder.
    first: Option<i64>,
    at_ms: i64,
    adopted: bool,
    processes: BTreeSet<i64>,
    reached: HashMap<String, Vec<(How, usize)>>,
}

impl Tree {
    /// Whether the command `leader` is held by the top, and so is all of this tree but the
    /// top.
    fn holds(&self, leader: i64) -> bool {
        leader != self.top && self.first == Some(leader)
    }
}

/// Which part of it all is a step's ([`crate::observer::Commanded`]).
#[derive(Debug, Clone, Copy)]
pub struct Commanded {
    /// How many lines had been read as the step started ([`Seen::place`]).
    pub place: u64,
    /// The process the command was. None where the step ran with none beside it, and every
    /// process this one started meanwhile is the step's.
    pub leader: Option<i64>,
    pub started_ms: i64,
    pub ended_ms: i64,
}

/// All that was said of the processes that `root` started.
#[derive(Debug)]
pub struct Seen {
    root: i64,
    /// How many lines were read.
    lines: u64,
    trees: BTreeMap<usize, Tree>,
    next: usize,
    /// Which tree each process is of.
    of: HashMap<i64, usize>,
    /// What each of those processes runs, as the observer said it: a new process runs what
    /// the one that made it does, until it runs something else.
    programs: HashMap<i64, Arc<str>>,
    /// The times in which events were dropped.
    lost: Vec<(i64, i64)>,
    /// Which lines could not be read.
    unread: Vec<u64>,
    /// The counts of what the tree used, about one a second, each with which line it was. A
    /// count may hold a process whose start is written after it, so a step's part is told
    /// only when all its processes are known.
    usage: Vec<(u64, Line)>,
    /// The latest time it said something of.
    pub latest_ms: i64,
    /// The time of its latest count of what was used.
    pub counted_ms: i64,
    /// Why it stopped, once it has said its last.
    pub ended: Option<Option<String>>,
}

impl Seen {
    pub fn of(root: i64) -> Seen {
        Seen {
            root,
            lines: 0,
            trees: BTreeMap::new(),
            next: 0,
            of: HashMap::new(),
            programs: HashMap::new(),
            lost: vec![],
            unread: vec![],
            usage: vec![],
            latest_ms: i64::MIN,
            counted_ms: i64::MIN,
            ended: None,
        }
    }

    /// Where it is now, for a step about to start.
    pub fn place(&self) -> u64 {
        self.lines
    }

    /// Add what one line says. The error is a line that could not be read.
    pub fn take(&mut self, line: &Result<Line, ()>) {
        if let Some(reached) = line.as_ref().ok().and_then(Reached::of) {
            return self.reached(&reached);
        }
        let number = self.lines;
        self.lines += 1;
        let Ok(line) = line else {
            self.unread.push(number);
            return;
        };
        if let Line::Fork { at_ms, .. } | Line::Lost { at_ms, .. } | Line::Mark { at_ms } = line {
            self.latest_ms = self.latest_ms.max(*at_ms);
        }
        match line {
            Line::Fork {
                at_ms,
                pid,
                ppid,
                adopted,
            } => self.started(*at_ms, *pid, *ppid, adopted.is_some()),
            Line::Exec { pid, path } if !path.is_empty() && self.of.contains_key(pid) => {
                self.programs.insert(*pid, path.as_str().into());
            }
            Line::Lost { at_ms, from_ms } => self.lost.push((from_ms.unwrap_or(*at_ms), *at_ms)),
            Line::Usage { at_ms, .. } => {
                self.counted_ms = self.counted_ms.max(*at_ms);
                self.usage.push((number, line.clone()));
            }
            Line::Observed { ended } => self.ended = Some(ended.clone()),
            _ => {}
        }
    }

    /// A process that began: of the tree of the one that made it, or the top of a new tree
    /// when the run made it, or when the system did and the observer follows it because its
    /// program is in a folder of the run's.
    fn started(&mut self, at_ms: i64, pid: i64, ppid: i64, adopted: bool) {
        let made_by_run = ppid == self.root;
        let tree = match self.of.get(&ppid) {
            Some(tree) if !made_by_run => Some(*tree),
            _ if made_by_run || adopted => {
                let tree = self.next;
                self.next += 1;
                self.trees.insert(
                    tree,
                    Tree {
                        top: pid,
                        at_ms,
                        adopted: !made_by_run,
                        ..Tree::default()
                    },
                );
                Some(tree)
            }
            _ => None,
        };
        // The number of one that ended may be given to another.
        if let Some(before) = self.of.remove(&pid).and_then(|tree| self.trees.get_mut(&tree)) {
            before.processes.remove(&pid);
        }
        let program = self.programs.get(&ppid).cloned();
        self.programs.remove(&pid);
        if let Some(tree) = tree {
            self.of.insert(pid, tree);
            let tree = self.trees.get_mut(&tree).expect("a process is of a tree that is kept");
            if ppid == tree.top {
                tree.first.get_or_insert(pid);
            }
            tree.processes.insert(pid);
            if let Some(program) = program {
                self.programs.insert(pid, program);
            }
        }
    }

    /// Add an open or a look.
    pub fn reached(&mut self, reached: &Reached) {
        self.lines += 1;
        self.latest_ms = self.latest_ms.max(reached.at_ms);
        let Some(tree) = self.of.get(&reached.pid).and_then(|tree| self.trees.get_mut(tree)) else {
            return;
        };
        let how = How {
            top: reached.pid == tree.top,
            look: !reached.is_open(),
            read: reached.mode.contains('r'),
            write: reached.mode.contains('w'),
            ok: reached.ok,
            as_asked: reached.as_asked,
            program: (!reached.resolved).then(|| self.programs.get(&reached.pid).cloned().unwrap_or_default()),
        };
        match tree.reached.get_mut(&*reached.path) {
            Some(ways) => match ways.iter_mut().find(|(way, _)| *way == how) {
                Some((_, times)) => *times += 1,
                None => ways.push((how, 1)),
            },
            None => {
                tree.reached.insert(reached.path.to_string(), vec![(how, 1)]);
            }
        }
    }

    /// A step's part of it: its command, which `root` started or whose holder it did, or with
    /// no leader each process it started while that `ran`; those descended from them; their
    /// opens, and of those the ones under none of the step's own folders and not a device;
    /// those in the system's folders counted apart. And what the step's processes opened or
    /// asked about inside `inputs`, the folder its command works in, when one is given. What
    /// a holder did is provable's doing and not the step's.
    ///
    /// What they did is given up with this: a step is asked about once.
    pub fn step(
        &mut self,
        ran: &Commanded,
        places: &Places,
        proven: usize,
        inputs: Option<&Path>,
    ) -> (Observed, Within) {
        let its = |tree: &Tree| {
            (ran.started_ms..=ran.ended_ms).contains(&tree.at_ms)
                && ran
                    .leader
                    .is_none_or(|leader| !tree.adopted && (leader == tree.top || tree.holds(leader)))
        };
        let (its, others) = std::mem::take(&mut self.trees)
            .into_iter()
            .partition::<BTreeMap<_, _>, _>(|(_, tree)| its(tree));
        self.trees = others;
        let mut trees: Vec<Tree> = its.into_values().collect();
        for pid in trees.iter().flat_map(|tree| &tree.processes) {
            self.of.remove(pid);
            self.programs.remove(pid);
        }
        for tree in &mut trees {
            if ran.leader.is_some_and(|leader| tree.holds(leader)) {
                tree.processes.remove(&tree.top);
                tree.reached
                    .values_mut()
                    .for_each(|ways| ways.retain(|(how, _)| !how.top));
            }
        }
        let processes: BTreeSet<i64> = trees.iter().flat_map(|tree| tree.processes.iter().copied()).collect();
        let mut within = Within {
            paths: BTreeSet::new(),
            whole: true,
        };
        let mut observed = Observed {
            proven_path_bytes: proven,
            processes: processes.len(),
            adopted: trees.iter().filter(|tree| tree.adopted).count(),
            unread: self.unread.iter().filter(|line| **line >= ran.place).count(),
            lost: self
                .lost
                .iter()
                .any(|(from, to)| *from <= ran.ended_ms && ran.started_ms <= *to),
            used: used_by(
                self.usage
                    .iter()
                    .filter(|(line, _)| *line >= ran.place)
                    .map(|(_, line)| line),
                &processes,
            ),
            ..Observed::default()
        };
        let mut paths: BTreeMap<String, BTreeSet<char>> = BTreeMap::new();
        let mut unplaced: BTreeMap<(String, String), (usize, usize)> = BTreeMap::new();
        for (path, ways) in trees.into_iter().flat_map(|tree| tree.reached) {
            for (how, times) in ways {
                within.add(inputs, &path, &how);
                if how.look {
                    observed.looks += times;
                } else {
                    observed.opens += times;
                    if path.len() > proven {
                        observed.longer += times;
                    }
                }
                // A path the observer could not make whole is under no folder that can be
                // told: counted, and not placed.
                if let Some(program) = how.program {
                    observed.unresolved += times;
                    let (all, failed) = unplaced.entry((program.to_string(), path.clone())).or_default();
                    *all += times;
                    *failed += if how.ok { 0 } else { times };
                    continue;
                }
                if places.is_own(&path) {
                    continue;
                }
                // What the system shipped is the same wherever that system is: its opens are
                // counted by folder under the system's build, and not listed file by file.
                if places.is_system(&path) {
                    if !how.look {
                        let system = observed.system.get_or_insert_with(System::default);
                        system.opens += times;
                        *system.folders.entry(folder(&path)).or_default() += times;
                    }
                    continue;
                }
                if !how.ok && places.is_hidden(&path) {
                    observed.refused += times;
                    continue;
                }
                if !how.look {
                    *observed.outside.entry(folder(&path)).or_default() += times;
                }
                // `r` and `w` for one opened, `s` for one asked about and not opened. One
                // that was looked for and not there is listed as that (`-`): make the file
                // and what the step does may change, as with one it read. One whose outcome
                // was not seen may be either, and is listed as both.
                let listed = paths.entry(path.clone()).or_default();
                if how.ok {
                    listed.extend(
                        [(how.read, 'r'), (how.write, 'w'), (how.look, 's')]
                            .into_iter()
                            .filter_map(|(so, letter)| so.then_some(letter)),
                    );
                }
                if !how.ok || how.as_asked {
                    listed.insert(absent(how.as_asked));
                }
            }
        }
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
}

/// What `lines` say of a step ([`Seen::step`]).
pub fn attributed(
    lines: &[Result<Line, ()>],
    root: i64,
    ran: &Commanded,
    places: &Places,
    proven: usize,
    inputs: Option<&Path>,
) -> (Observed, Within) {
    let mut seen = Seen::of(root);
    for line in lines {
        seen.take(line);
    }
    seen.step(ran, places, proven, inputs)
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

impl Places<'_> {
    /// In a folder of the step's own, or a device.
    fn is_own(&self, path: &str) -> bool {
        self.own.iter().any(|own| Path::new(path).starts_with(own)) || path == "/dev" || path.starts_with("/dev/")
    }

    fn is_system(&self, path: &str) -> bool {
        let under = |folders: &[&str]| folders.iter().any(|folder| Path::new(path).starts_with(folder));
        under(self.system) && !under(self.not_system)
    }

    /// In the folder confinement hid from the step: a read there that failed was refused.
    fn is_hidden(&self, path: &str) -> bool {
        self.hidden.is_some_and(|hidden| Path::new(path).starts_with(hidden))
    }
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

impl Within {
    fn add(&mut self, inputs: Option<&Path>, path: &str, how: &How) {
        let Some(inputs) = inputs else { return };
        let here = Path::new(path).strip_prefix(inputs);
        match (&how.program, here) {
            (None, Ok(inside)) => {
                // One whose outcome was not seen may have been found through a link, and what
                // it led to is not told.
                if how.ok && how.as_asked {
                    self.whole = false;
                }
                if let Some(inside) = inside.to_str().filter(|inside| !inside.is_empty()) {
                    self.paths.insert(inside.to_owned());
                }
            }
            (None, Err(_)) => {}
            // Not whole: an absolute path that is elsewhere is not here; anything else may be.
            (Some(_), here) => {
                if !path.starts_with('/') || here.is_ok() {
                    self.whole = false;
                }
            }
        }
    }
}

/// What `processes` used, from the counts in `lines`: their part of what the tree used is
/// their part of the time it ran. A stretch in which none of them ran is none of theirs.
/// It is asked once all of the step's processes are known, since a count may hold one whose
/// start is written after it. None when no count holds any of them.
fn used_by<'a>(lines: impl Iterator<Item = &'a Line>, processes: &BTreeSet<i64>) -> Option<Used> {
    let add = |sum: &mut Option<f64>, microjoules: f64| *sum = Some(sum.unwrap_or(0.0) + microjoules / 1e6);
    let mut all: Option<Used> = None;
    for line in lines {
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

/// The folder a path is counted under: its first two parts.
fn folder(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).take(2).collect();
    format!("/{}", parts.join("/"))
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
