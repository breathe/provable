//! What a step's record holds under `output` that others compute with, typed: what its
//! processes used, what an observer saw of them, where it ran, and how long each part took.
//!
//! What writes a record fills these same types, so a reader and a writer cannot differ. A
//! field may be added, which an earlier reader passes over and a later one finds absent. Any
//! other change of a shape here is a new version of the step's record.

use crate::StepRecord;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// What a step's record says of one thing. That it was looked for and not seen is an answer
/// of its own, with the reason: it is never none, or zero.
#[derive(Debug, Clone, PartialEq)]
pub enum Said<T> {
    /// Nothing: it did not apply, the step ended before it, or an earlier provable wrote
    /// the record and did not say.
    Nothing,
    /// It was not seen, and why.
    Unseen(String),
    Seen(T),
}

impl<T> Said<T> {
    /// What was seen, for whoever treats the other two alike.
    pub fn seen(self) -> Option<T> {
        match self {
            Said::Seen(value) => Some(value),
            _ => None,
        }
    }
}

/// A value of a record that is not of the shape its version gives it: which, and why.
#[derive(Debug)]
pub struct Unreadable {
    pub value: &'static str,
    pub why: serde_json::Error,
}

impl std::fmt::Display for Unreadable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the step's `{}` cannot be read: {}", self.value, self.why)
    }
}

impl std::error::Error for Unreadable {}

impl StepRecord {
    /// What its command's processes used of the machine.
    pub fn usage(&self) -> Result<Said<Usage>, Unreadable> {
        self.said("usage", "unobserved")
    }

    /// What the machine's observer saw of it.
    pub fn seen(&self) -> Result<Said<Observed>, Unreadable> {
        self.said("observed", "not_observed")
    }

    /// The machine it ran on.
    pub fn ran_on(&self) -> Result<Option<RanOn>, Unreadable> {
        self.typed("ran_on")
    }

    /// Each part of it in order; none for a step that did not begin.
    pub fn phases(&self) -> Result<Vec<Phase>, Unreadable> {
        Ok(self.typed("phases")?.unwrap_or_default())
    }

    /// The value `name`, which says under `unseen` why it was not seen.
    fn said<T: DeserializeOwned>(&self, name: &'static str, unseen: &str) -> Result<Said<T>, Unreadable> {
        if let Some(why) = self.observed(name)[unseen].as_str() {
            return Ok(Said::Unseen(why.to_owned()));
        }
        Ok(self.typed(name)?.map_or(Said::Nothing, Said::Seen))
    }

    fn typed<T: DeserializeOwned>(&self, value: &'static str) -> Result<Option<T>, Unreadable> {
        let there = match self.observed(value) {
            serde_json::Value::Null => None,
            there => Some(there.clone()),
        };
        there
            .map(serde_json::from_value)
            .transpose()
            .map_err(|why| Unreadable { value, why })
    }
}

/// One part of a step, and how long it took.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Phase {
    pub phase: String,
    pub seconds: f64,
}

/// The machine a step's command ran on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RanOn {
    /// As Nix names it, `aarch64-darwin`.
    pub system: String,
    /// That system's name and version, when it says it.
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub processor: Option<String>,
}

/// What a command and the processes it started have used so far.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    /// Processor time in user code and in the system for it: of the command and of every
    /// process waited for below it.
    pub user_seconds: f64,
    pub system_seconds: f64,
    /// The memory the processes held at the newest reading, added up.
    pub memory_bytes: u64,
    /// The most they held at any one reading.
    pub memory_peak_bytes: u64,
    /// What the disk was asked for, and not what was found in the system's cache.
    pub disk_read_bytes: u64,
    pub disk_written_bytes: u64,
    /// The processor's energy, where the system says it (macOS).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub energy_joules: Option<f64>,
    /// Whether the command was read once it had ended, so that its time is all of it. False
    /// while it runs, and for one whose exit another program took first.
    pub whole: bool,
    /// How many processes were read.
    pub processes: usize,
    /// The part of the processor time, from 0 to 1, that belongs to processes that were
    /// read: what the counts that no parent adds up are of. Absent where nothing is missed
    /// by a process ending between two readings.
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub covered: Option<f64>,
}

/// How busy the whole machine was while a step's command ran (`output.machine_activity`). It
/// is context for reading the step's own numbers and decides nothing. What the system does
/// not say is absent. Steps overlap, so these are not to be added over steps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MachineActivity {
    /// Processor time, over every processor.
    pub cpu_seconds: MachineCpu,
    /// How many processors that is over: those the system counts as online, whatever this
    /// command may use of them. Absent in a record made before this was kept, or when the
    /// system does not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub processors: Option<usize>,
    /// For how much of the command's time the machine's own count was up to date, and how
    /// long the command ran. macOS brings it up to date about once a second. What happened in
    /// the rest is unknown.
    pub covered_seconds: f64,
    pub step_seconds: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<MachineMemory>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<MachineDisk>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<MachineGpu>,
    /// The programs outside the run that used the most. Absent for a command that ended
    /// within half a second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_programs: Option<OtherPrograms>,
}

/// Whose processor time it was.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MachineCpu {
    /// The step's own processes.
    pub step: f64,
    /// The other steps of its run, and the provable that runs them.
    pub rest_of_run: f64,
    /// Everything else on the machine, whatever started it: other runs, a build by the Nix
    /// daemon (for this run too), and any other program.
    pub outside_run: f64,
}

/// The machine's memory while the command ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MachineMemory {
    pub total_bytes: u64,
    /// The most that was in use at any one reading, a second apart: not counting what the
    /// system can drop at once, such as files it keeps at hand.
    pub used_peak_bytes: u64,
    /// What was moved out to disk for lack of room, and what had to be brought back.
    pub moved_out_bytes: u64,
    pub returned_bytes: u64,
    /// How long at least one program was held up for lack of memory (Linux).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waited_seconds: Option<f64>,
}

/// What all the machine's disks read and wrote while the command ran.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MachineDisk {
    pub read_bytes: u64,
    pub written_bytes: u64,
}

/// How busy the machine's graphics processor was, the busiest where there are several: the
/// part of the time it worked, from 0 to 1, as the mean of so many `readings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct MachineGpu {
    pub busy: f64,
    pub readings: usize,
}

/// The programs outside the step's run, from two readings of the machine's processes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct OtherPrograms {
    /// How far apart the two readings were: the first is made half a second into the command.
    pub over_seconds: f64,
    /// What every program outside the run used, those not listed too. Less than
    /// `cpu_seconds.outside_run` where a process ended between the readings or was not read.
    pub cpu_seconds: f64,
    /// The five that used the most processor time and the three that held the most memory,
    /// by the time they used.
    pub most: Vec<Program>,
    /// How many processes the system did not let this user read (other users', on macOS).
    pub unread_processes: usize,
}

/// The processes of one name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Program {
    /// As the system names it. Its arguments are never recorded: they may hold a secret.
    pub name: String,
    pub processes: usize,
    pub cpu_seconds: f64,
    pub memory_bytes: u64,
}

/// One line of a step's usage history (`runs/<run>/usage/<step>.jsonl`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub at: String,
    /// How long the command had run.
    pub seconds: f64,
    #[serde(flatten)]
    pub used: Usage,
}

/// The newest whole line of a step's usage history.
pub fn newest(run_dir: &Path, step: &str) -> Option<Reading> {
    let text = fs::read_to_string(crate::runs::usage(run_dir, step)).ok()?;
    text.lines().rev().find_map(|line| serde_json::from_str(line).ok())
}

/// `bytes` in the unit a person would say it in.
pub fn size(bytes: u64) -> String {
    match bytes as f64 {
        b if b >= 1e9 => format!("{:.1} GB", b / 1e9),
        b if b >= 1e6 => format!("{:.0} MB", b / 1e6),
        b => format!("{:.0} kB", b / 1e3),
    }
}

/// What was used, in words: the disk and the energy only where there is some to speak of.
pub fn said(used: &Usage) -> String {
    let mut words = format!(
        "{:.1} s of processor time, {} of memory at most",
        used.user_seconds + used.system_seconds,
        size(used.memory_peak_bytes),
    );
    for (bytes, how) in [
        (used.disk_read_bytes, "read from disk"),
        (used.disk_written_bytes, "written to disk"),
    ] {
        if bytes >= 1_000_000 {
            words += &format!(", {} {how}", size(bytes));
        }
    }
    if let Some(joules) = used.energy_joules.filter(|joules| *joules >= 1.0) {
        words += &format!(", {joules:.0} J");
    }
    words
}

/// What a step's processes used, as an observer that covers `usage` counted it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Used {
    /// How long they ran, over every processor.
    pub cpu_seconds: f64,
    /// How long anything on the machine ran, over the stretches in which they did.
    pub machine_cpu_seconds: f64,
    /// Their part of the processor's energy, reckoned from their part of the time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy_joules: Option<f64>,
    /// What that is a part of: all that was drawn over the same stretches, by what
    /// `energy_by` names (`cores`, or the whole `package`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drawn_joules: Option<f64>,
    /// `none` where the machine's processor counts no energy, and so none is said.
    pub energy_by: String,
    /// The bytes they had from other machines and gave them, where the observer counts
    /// them: what the programs were sent and sent, not what went over the machine's own
    /// loopback nor what the network's protocols add.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub received_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_bytes: Option<u64>,
    /// Whether it is all of it: counted up to the step's end, with nothing lost.
    pub whole: bool,
}

/// The opens of files the operating system shipped: the system's `build`, how many, and
/// how many by folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct System {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    pub opens: usize,
    pub folders: BTreeMap<String, usize>,
}

/// Opens the observer could not place, of one kind: by one `program` (empty when the
/// observer did not say what the process ran), of one `path` as the kernel gave it; how
/// many, and how many of those failed (the file was looked for and not opened).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Unplaced {
    pub program: String,
    pub path: String,
    pub opens: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub failed: usize,
}

/// What a step record says of what was observed of it (`output.observed`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Observed {
    /// The observer, as it named itself, its version, and the kinds of event it said it
    /// writes: a kind it does not cover is not seen, and its absence here says nothing.
    pub observer: String,
    pub version: String,
    pub covers: Vec<String>,
    /// Which processes the observer said it follows (`descendants`, and for one given the
    /// run's folders, the programs under them that the system starts), and how many of
    /// the step's processes it followed for that and not by descent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follows: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub adopted: usize,
    /// The length of the path the observer reported whole when the run proved it, before
    /// any step, and how many of the step's opens were of a longer path: those were not
    /// proven to be whole.
    #[serde(default)]
    pub proven_path_bytes: usize,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub longer: usize,
    /// How many processes descended from the step's command, and how many files they
    /// opened in all.
    pub processes: usize,
    pub opens: usize,
    /// How many files they asked about without opening (`stat`, `access`), where the
    /// observer covers that (`look`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub looks: usize,
    /// Of those, the opens of files outside the step's own folders, the Nix store and the
    /// devices: how many by the folder the file is in (its first two parts), and each path
    /// once with how it was opened or asked about (`r`, `w`; `s` for one asked about and
    /// there; `-` for one looked for and not there, or `?` when its path is only the name
    /// as the program asked for it, links not followed; and both for one whose outcome was
    /// not seen), in order of path, up to a limit.
    pub outside: BTreeMap<String, usize>,
    pub paths: Vec<(String, String)>,
    /// The opens of files the operating system shipped, where it keeps those apart: not
    /// among `outside`, since they are the system's build and not this machine's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<System>,
    /// How many opens and looks the step's confinement refused: those that failed of what it
    /// hid from the step (the home folder of whoever ran provable, or all of the machine but
    /// what is named). Not among `outside` or `paths`: the answer is the same whatever is
    /// there, so it is one the key need not fix.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub refused: usize,
    /// How many opens were of a path the observer could not make whole.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unresolved: usize,
    /// Those opens by what is known of each: the program that made it and the path as the
    /// kernel gave it, which is not whole (what follows a link, or a name relative to a
    /// folder that could not be told). The most frequent first, up to a limit, with how
    /// many kinds more there were.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unplaced: Vec<Unplaced>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unplaced_more: usize,
    /// How many paths more there were than are listed.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub more: usize,
    /// Whether the kernel dropped events while the step's command ran: what is listed is
    /// then not all there was.
    pub lost: bool,
    /// Whether the observer had not written up to the step's end when the step was read:
    /// the same, for another reason.
    pub behind: bool,
    /// Lines of the observer's that could not be read.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub unread: usize,
    /// What the step's processes used, where the observer covers that (`usage`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<Used>,
}

fn is_zero(count: &usize) -> bool {
    *count == 0
}

#[cfg(test)]
mod tests;
