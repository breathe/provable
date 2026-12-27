//! How busy the whole machine was while a command ran: what its processors, memory, disks
//! and graphics processors did, and which other programs used the most. It is context for
//! reading the command's own numbers (`provable_steps::output::MachineActivity`).
//!
//! All of it is what the system tells any user. The totals are read as the command starts,
//! once a second and as it ends; every process of the machine only twice, once the command
//! has run for a little and as it ends, so a short command does not pay for it.
//! On a Mac with 18 processors and a few hundred processes, on 2026-12-26, one reading of
//! the totals took 0.1 ms and one of the processes 2.5 ms.

use crate::follow;
use crate::usage::Counts;
use provable_steps::output::{
    MachineActivity, MachineCpu, MachineDisk, MachineGpu, MachineMemory, OtherPrograms, Program,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
#[path = "machine_macos.rs"]
mod system;
#[cfg(not(target_os = "macos"))]
#[path = "machine_linux.rs"]
mod system;

/// How often the totals are read while a command runs.
const EVERY: Duration = Duration::from_secs(1);
/// How long a command has run when every process is first read.
const PROGRAMS_AFTER: Duration = Duration::from_millis(500);
/// How many programs are named for the processor time they used, and for their memory.
const BUSIEST: usize = 5;
const LARGEST: usize = 3;

/// What the machine as a whole has done since it started, and what it holds now. What the
/// system does not say is none.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Totals {
    /// Processor time in which something ran, and in all, over every processor: seconds.
    pub busy: f64,
    pub all: f64,
    /// How many processors that is over.
    pub processors: usize,
    pub memory: Option<Memory>,
    /// Bytes read from the disks and written to them.
    pub disk: Option<(u64, u64)>,
    /// How much of the time the busiest graphics processor works now, from 0 to 1.
    pub gpu: Option<f64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Memory {
    pub total: u64,
    pub used: u64,
    /// Bytes brought back from where memory was moved to for lack of room, and moved there.
    pub returned: u64,
    pub moved_out: u64,
    /// How long something waited for memory, in seconds.
    pub waited: Option<f64>,
}

/// One process of the machine.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Process {
    pub parent: i32,
    /// When it started, in the system's own unit: a number is used again.
    pub born: u64,
    pub name: String,
    /// The processor time it has used itself, in seconds, and the memory it holds.
    pub cpu: f64,
    pub memory: u64,
}

/// Every process that this user may read, and how many there are that it may not.
#[derive(Debug, Clone, Default)]
pub(crate) struct Processes {
    pub each: BTreeMap<i32, Process>,
    pub unread: usize,
}

/// The processor time of the commands this process runs or has run, in microseconds.
static OF_COMMANDS: AtomicI64 = AtomicI64::new(0);
/// The leaders of the commands that run now: one that the service manager started is no
/// descendant of this process.
static LEADERS: Mutex<BTreeSet<i32>> = Mutex::new(BTreeSet::new());

/// The processor time of this process and of every command it has run, in seconds.
fn of_run() -> f64 {
    let own = follow::read(std::process::id() as i32).map_or(0.0, |counts: Counts| counts.user + counts.system);
    own + OF_COMMANDS.load(Ordering::Relaxed) as f64 / 1e6
}

/// One command's reading of the machine, from its start.
pub(crate) struct Watch {
    leader: i32,
    began: Instant,
    looked: Instant,
    first: Totals,
    last: Totals,
    run_before: f64,
    /// What of the command's own time is in [`OF_COMMANDS`], in microseconds.
    said: i64,
    memory_peak: u64,
    gpu: Vec<f64>,
    processes: Option<(Instant, Processes)>,
}

impl Watch {
    pub fn begin(leader: i32) -> Watch {
        LEADERS.lock().unwrap_or_else(PoisonError::into_inner).insert(leader);
        let first = system::totals();
        Watch {
            leader,
            began: Instant::now(),
            looked: Instant::now(),
            last: first.clone(),
            memory_peak: first.memory.map_or(0, |memory| memory.used),
            gpu: first.gpu.into_iter().collect(),
            first,
            run_before: of_run(),
            said: 0,
            processes: None,
        }
    }

    /// The command has used `own` seconds of processor time so far. Read the machine when
    /// that is due.
    pub fn look(&mut self, own: f64) {
        self.say(own);
        if self.looked.elapsed() >= EVERY {
            self.read();
        }
        if self.processes.is_none() && self.began.elapsed() >= PROGRAMS_AFTER {
            self.processes = Some((Instant::now(), system::processes()));
        }
    }

    fn say(&mut self, own: f64) {
        let now = (own * 1e6) as i64;
        OF_COMMANDS.fetch_add(now - self.said, Ordering::Relaxed);
        self.said = now;
    }

    fn read(&mut self) {
        self.looked = Instant::now();
        self.last = system::totals();
        self.memory_peak = self.memory_peak.max(self.last.memory.map_or(0, |memory| memory.used));
        self.gpu.extend(self.last.gpu);
    }

    /// The command has ended, having used `own` seconds of processor time in the processes
    /// `its`: what the machine did meanwhile.
    pub fn end(&mut self, own: f64, its: &BTreeSet<i32>) -> Option<MachineActivity> {
        self.say(own);
        self.read();
        let seconds = self.began.elapsed().as_secs_f64();
        let run = of_run() - self.run_before;
        let programs = self.processes.take().map(|(at, before)| {
            let now = system::processes();
            let mut ours = its.clone();
            ours.insert(std::process::id() as i32);
            ours.extend(&*LEADERS.lock().unwrap_or_else(PoisonError::into_inner));
            others(&before, &now, &ours, at.elapsed().as_secs_f64())
        });
        let mut activity = activity(&self.first, &self.last, seconds, own, run)?;
        if let Some(memory) = &mut activity.memory {
            memory.used_peak_bytes = self.memory_peak;
        }
        activity.gpu = (!self.gpu.is_empty()).then(|| MachineGpu {
            busy: self.gpu.iter().sum::<f64>() / self.gpu.len() as f64,
            readings: self.gpu.len(),
        });
        activity.other_programs = programs;
        Some(activity)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        LEADERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.leader);
    }
}

/// What the machine did between `first` and `last`, which are `seconds` apart, when a command
/// used `own` seconds of processor time and its whole run `run`, itself included.
///
/// A system may bring its totals up to date only now and then. How much time they say has
/// passed, on every processor, is how much they cover. None when that is nothing.
fn activity(first: &Totals, last: &Totals, seconds: f64, own: f64, run: f64) -> Option<MachineActivity> {
    let processors = last.processors.max(1) as f64;
    let covered = ((last.all - first.all) / processors).min(seconds);
    if covered <= 0.0 {
        return None;
    }
    let rest = (run - own).max(0.0);
    let since = |now: u64, then: u64| now.saturating_sub(then);
    Some(MachineActivity {
        cpu_seconds: MachineCpu {
            step: own,
            rest_of_run: rest,
            outside_run: (last.busy - first.busy - own - rest).max(0.0),
        },
        processors: (last.processors > 0).then_some(last.processors),
        covered_seconds: covered,
        step_seconds: seconds,
        memory: first.memory.zip(last.memory).map(|(first, last)| MachineMemory {
            total_bytes: last.total,
            used_peak_bytes: last.used,
            returned_bytes: since(last.returned, first.returned),
            moved_out_bytes: since(last.moved_out, first.moved_out),
            waited_seconds: last.waited.zip(first.waited).map(|(now, then)| (now - then).max(0.0)),
        }),
        // A disk that was taken away meanwhile takes its counts along.
        disk: first.disk.zip(last.disk).and_then(|(first, last)| {
            Some(MachineDisk {
                read_bytes: last.0.checked_sub(first.0)?,
                written_bytes: last.1.checked_sub(first.1)?,
            })
        }),
        gpu: None,
        other_programs: None,
    })
}

/// The programs that are none of the run's, which descends from `ours`, by what each did
/// between two readings `seconds` apart: those that used the most processor time, and those
/// that hold the most memory at the second.
fn others(before: &Processes, now: &Processes, ours: &BTreeSet<i32>, seconds: f64) -> OtherPrograms {
    // A process is the run's when it or one above it is.
    let of_run = |pid: i32| {
        let mut at = pid;
        // No tree is as deep as this; numbers read at different moments might make a ring.
        for _ in 0..1000 {
            if ours.contains(&at) {
                return true;
            }
            match now.each.get(&at) {
                Some(process) if process.parent > 0 => at = process.parent,
                _ => return false,
            }
        }
        false
    };
    let mut programs: BTreeMap<&str, Program> = BTreeMap::new();
    for (pid, process) in now.each.iter().filter(|(pid, _)| !of_run(**pid)) {
        let then = before.each.get(pid).filter(|then| then.born == process.born);
        let program = programs.entry(&process.name).or_insert_with(|| Program {
            name: process.name.clone(),
            ..Program::default()
        });
        program.processes += 1;
        program.cpu_seconds += (process.cpu - then.map_or(0.0, |then| then.cpu)).max(0.0);
        program.memory_bytes += process.memory;
    }
    let mut programs: Vec<Program> = programs.into_values().collect();
    let cpu_seconds = programs.iter().map(|program| program.cpu_seconds).sum();
    programs.sort_by_key(|one| std::cmp::Reverse(one.memory_bytes));
    let rest = programs.split_off(LARGEST.min(programs.len()));
    let largest: BTreeSet<String> = programs.iter().map(|program| program.name.clone()).collect();
    programs.extend(rest);
    programs.sort_by(|one, other| other.cpu_seconds.total_cmp(&one.cpu_seconds));
    let mut place = 0;
    programs.retain(|program| {
        place += 1;
        (place <= BUSIEST && program.cpu_seconds > 0.0) || largest.contains(&program.name)
    });
    OtherPrograms {
        over_seconds: seconds,
        cpu_seconds,
        most: programs,
        unread_processes: now.unread,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(parent: i32, born: u64, name: &str, cpu: f64, memory: u64) -> Process {
        Process {
            parent,
            born,
            name: name.into(),
            cpu,
            memory,
        }
    }

    /// What is neither the step's nor its run's is everything else's, and how much of the
    /// step that is known for is what the system's own totals say has passed.
    #[test]
    fn the_machines_time_is_the_steps_its_runs_and_everything_elses() {
        let processors = 4;
        let memory = |used, returned, moved_out, waited| {
            Some(Memory {
                total: 100,
                used,
                returned,
                moved_out,
                waited,
            })
        };
        let first = Totals {
            busy: 100.0,
            all: 1_000.0,
            processors,
            memory: memory(40, 5, 6, Some(1.0)),
            disk: Some((10, 20)),
            gpu: None,
        };
        let last = Totals {
            busy: 109.0,
            all: 1_000.0 + 3.0 * 4.0,
            processors,
            memory: memory(50, 7, 6, Some(1.5)),
            disk: Some((15, 20)),
            gpu: None,
        };
        let seen = activity(&first, &last, 4.0, 2.0, 3.0).unwrap();
        let cpu = &seen.cpu_seconds;
        assert_eq!((cpu.step, cpu.rest_of_run, cpu.outside_run), (2.0, 1.0, 6.0));
        assert!(
            (seen.covered_seconds - 3.0).abs() < 1e-6 && seen.step_seconds == 4.0,
            "{seen:?}"
        );
        let memory = seen.memory.unwrap();
        assert_eq!((memory.returned_bytes, memory.moved_out_bytes), (2, 0));
        assert_eq!(memory.waited_seconds, Some(0.5));
        assert_eq!(seen.disk.unwrap().read_bytes, 5);
        // Totals that were not brought up to date meanwhile say nothing, and not that the
        // machine was quiet.
        assert_eq!(activity(&first, &first, 0.1, 0.0, 0.0), None);
        // Nor do counts that went back: they began again, or lost one of what they add up.
        assert_eq!(activity(&last, &first, 4.0, 0.0, 0.0), None);
        let less = Totals {
            disk: Some((9, 20)),
            ..last.clone()
        };
        assert_eq!(activity(&first, &less, 4.0, 2.0, 3.0).unwrap().disk, None);
        // What a system does not say is left out.
        let silent = Totals {
            memory: None,
            disk: None,
            ..last
        };
        let seen = activity(&first, &silent, 4.0, 2.0, 3.0).unwrap();
        assert_eq!((seen.memory, seen.disk), (None, None));
    }

    /// A share of the machine is of the processors its time was counted over, so the record
    /// says how many, and says nothing where the system does not.
    #[test]
    fn the_machines_time_is_recorded_with_how_many_processors_it_is_over() {
        let counted = |processors| {
            let first = Totals {
                processors,
                ..Totals::default()
            };
            let last = Totals {
                busy: 6.0,
                all: 12.0,
                ..first.clone()
            };
            activity(&first, &last, 4.0, 2.0, 3.0).unwrap()
        };
        assert_eq!((counted(4).processors, counted(4).covered_seconds), (Some(4), 3.0));
        assert_eq!(counted(0).processors, None);
    }

    /// Other programs are named by what they did between the readings, and not by what they
    /// had done before; processes of one name are one program; the run's own are left out,
    /// however deep; and a number that was given to a new process is a new process.
    #[test]
    fn the_programs_named_are_the_busiest_and_largest_that_are_none_of_the_runs() {
        let before = Processes {
            each: BTreeMap::from([
                (1, process(0, 1, "init", 500.0, 1)),
                (20, process(1, 2, "indexer", 90.0, 5)),
                (21, process(1, 2, "indexer", 1.0, 5)),
                (30, process(1, 3, "old", 70.0, 5)),
                (40, process(1, 4, "hoarder", 3.0, 900)),
            ]),
            unread: 0,
        };
        let mut each = BTreeMap::from([
            (1, process(0, 1, "init", 500.0, 1)),
            (10, process(1, 9, "provable", 9.0, 5)),
            (11, process(10, 9, "sh", 9.0, 5)),
            (12, process(11, 9, "compiler", 50.0, 5_000)),
            (20, process(1, 2, "indexer", 92.0, 5)),
            (21, process(1, 2, "indexer", 2.0, 5)),
            (30, process(1, 8, "new", 2.0, 5)),
            (40, process(1, 4, "hoarder", 3.0, 900)),
            (50, process(1, 9, "service_managers_child", 9.0, 5)),
        ]);
        for pid in 100..110 {
            each.insert(pid, process(1, 9, &format!("small{pid}"), 0.5, 2));
        }
        let now = Processes { each, unread: 4 };
        let seen = others(&before, &now, &BTreeSet::from([10, 50]), 3.0);
        let named: Vec<(&str, usize, f64)> = seen
            .most
            .iter()
            .map(|program| (program.name.as_str(), program.processes, program.cpu_seconds))
            .collect();
        assert_eq!(named[..2], [("indexer", 2, 3.0), ("new", 1, 2.0)]);
        assert!(named.contains(&("hoarder", 1, 0.0)), "{named:?}");
        assert!(named.len() <= BUSIEST + LARGEST, "{named:?}");
        for ours in ["provable", "sh", "compiler", "service_managers_child", "init"] {
            assert!(!named.iter().any(|(name, ..)| *name == ours), "{ours}: {named:?}");
        }
        // Of all of them, those not named too, so what is missing from the list can be told.
        assert_eq!((seen.cpu_seconds, seen.unread_processes), (10.0, 4));
        assert_eq!(seen.over_seconds, 3.0);
    }

    /// The system here says what the machine has done, and names this very process.
    #[test]
    fn this_machine_says_what_it_does_and_what_runs_on_it() {
        let totals = system::totals();
        assert!(
            totals.processors > 0 && totals.busy > 0.0 && totals.all >= totals.busy,
            "{totals:?}"
        );
        let memory = totals.memory.unwrap();
        assert!(memory.used > 0 && memory.used <= memory.total, "{memory:?}");
        assert!(totals.gpu.is_none_or(|busy| (0.0..=1.0).contains(&busy)), "{totals:?}");
        let own = &system::processes().each[&(std::process::id() as i32)];
        assert!(own.memory > 0 && own.born > 0 && own.parent > 0, "{own:?}");
        assert!(own.name.starts_with("provable_"), "{own:?}");
    }

    /// A command that waits while two others work, one of the same run's and one that is
    /// nobody's here, says whose each one's time was, and names the program it does not know.
    #[test]
    fn a_command_that_waits_says_who_kept_the_machine_busy() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("load");
        // Before this process runs any command, so that the load is the system's to adopt.
        assert!(crate::tests::actor("starts_a_load", &file).status().unwrap().success());
        let load = crate::tests::pid_in(&file);
        let never = std::sync::atomic::AtomicBool::new(false);
        let run = |script: &str| {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", script]);
            let limits = |timeout| crate::Limits {
                timeout,
                ..Default::default()
            };
            // The one that works is stopped well after the one that waits has ended.
            crate::run(command, limits(Some(Duration::from_secs(5))), &never)
                .unwrap()
                .activity
                .unwrap()
        };
        let of_load = || system::processes().each[&load].clone();
        let before = of_load();
        let seen = std::thread::scope(|scope| {
            scope.spawn(|| run("while :; do :; done"));
            std::thread::sleep(Duration::from_millis(100));
            run("sleep 3")
        });
        let used = of_load().cpu - before.cpu;
        rustix::process::kill_process(
            rustix::process::Pid::from_raw(load).unwrap(),
            rustix::process::Signal::KILL,
        )
        .unwrap();
        let cpu = &seen.cpu_seconds;
        assert!(seen.step_seconds >= 3.0 && seen.covered_seconds > 1.0, "{seen:?}");
        assert!(cpu.step < 0.5, "{seen:?}");
        // How much each had of a processor depends on what else runs here: it is compared
        // with what it had.
        assert!(cpu.rest_of_run > 0.1, "{seen:?}");
        assert!(used > 0.1 && cpu.outside_run >= 0.3 * used, "{used} {seen:?}");
        let others = seen.other_programs.unwrap();
        assert!(
            others.over_seconds > 2.0 && others.cpu_seconds >= 0.3 * used,
            "{others:?}"
        );
        // Named, unless five others did more.
        let named = |program: &Program| program.name == before.name && program.cpu_seconds > 0.0;
        let busier = others
            .most
            .iter()
            .filter(|program| program.cpu_seconds >= 0.3 * used)
            .count();
        assert!(
            others.most.iter().any(named) || busier >= BUSIEST,
            "{} {others:?}",
            before.name
        );
        assert!(!others.most.iter().any(|program| program.name == "sleep"), "{others:?}");
    }
}
