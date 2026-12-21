//! What a step's command uses of the machine, kept while it runs and with its record.
//!
//! The supervisor reads it (`provable_supervise::Usage`); this writes down what it is told.
//! A command that runs for a second or more has a history: one line at its first second,
//! then one each second, then further apart as it goes on, so a run of an hour leaves some
//! hundreds of lines and no run leaves many. What it came to is in the step's record, for
//! every command that ran.

use provable_supervise::Usage;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How long a command runs before its history begins, and the least between two lines.
const FROM: Duration = Duration::from_secs(1);
/// After a while, the next line comes when the command has run this part longer.
const PART: u32 = 60;

/// One line of a step's history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Reading {
    pub at: String,
    /// How long the command had run.
    pub seconds: f64,
    #[serde(flatten)]
    pub used: Usage,
}

/// Where the history of `step` in a run is.
pub fn file(run_dir: &Path, step: &str) -> PathBuf {
    run_dir.join("usage").join(format!("{step}.jsonl"))
}

/// Whether a line is due after `ran`, the last having been written at `last`.
fn due(ran: Duration, last: Option<Duration>) -> bool {
    match last {
        None => ran >= FROM,
        Some(last) => ran.saturating_sub(last) >= FROM.max(last / PART),
    }
}

/// Writes a step's history as its command runs. What cannot be written is not: the step
/// goes on, and its record still says what it came to.
pub struct History {
    path: PathBuf,
    began: Instant,
    last: Option<Duration>,
}

impl History {
    pub fn begin(run_dir: &Path, step: &str) -> History {
        History {
            path: file(run_dir, step),
            began: Instant::now(),
            last: None,
        }
    }

    pub fn told(&mut self, used: &Usage) {
        let ran = self.began.elapsed();
        if !due(ran, self.last) {
            return;
        }
        self.last = Some(ran);
        let reading = Reading {
            at: provable_steps::timestamp(SystemTime::now()),
            seconds: ran.as_secs_f64(),
            used: used.clone(),
        };
        let _ = (|| {
            fs::create_dir_all(self.path.parent().expect("usage/<step>.jsonl"))?;
            let mut line = serde_json::to_vec(&reading)?;
            line.push(b'\n');
            fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)?
                .write_all(&line)
        })();
    }
}

/// The newest whole line of a step's history.
pub fn newest(run_dir: &Path, step: &str) -> Option<Reading> {
    let text = fs::read_to_string(file(run_dir, step)).ok()?;
    text.lines().rev().find_map(|line| serde_json::from_str(line).ok())
}

/// What a step's record says of it: the counts, or why there are none.
pub fn recorded(used: Option<&Usage>) -> serde_json::Value {
    match used {
        Some(used) => serde_json::to_value(used).expect("plain data"),
        None => serde_json::json!({ "unobserved": "the system showed none of its processes" }),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A history is as long as the logarithm of its run: a day's is under a thousand lines,
    /// and no two lines are more than a sixtieth of the run apart, or a second.
    #[test]
    fn a_long_run_leaves_a_short_history() {
        let (mut last, mut lines) = (None, 0);
        for quarter in 0..(24 * 60 * 60 * 4) {
            let ran = Duration::from_millis(quarter * 250);
            if due(ran, last) {
                if let Some(last) = last {
                    let apart = (ran - last).as_secs_f64();
                    assert!(apart <= 1.25 + ran.as_secs_f64() / 60.0, "{apart} at {ran:?}");
                }
                (last, lines) = (Some(ran), lines + 1);
            }
        }
        assert!((60..1000).contains(&lines), "{lines}");
    }

    /// A line cut short, as one read while it is written, is passed over.
    #[test]
    fn the_newest_whole_line_is_read() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(newest(dir.path(), "a"), None);
        let mut history = History::begin(dir.path(), "a");
        history.told(&Usage::default());
        assert_eq!(newest(dir.path(), "a"), None, "it has not run for a second");
        history.began -= FROM;
        history.told(&Usage {
            memory_peak_bytes: 7,
            ..Usage::default()
        });
        let path = file(dir.path(), "a");
        let whole = fs::read_to_string(&path).unwrap();
        fs::write(&path, format!("{whole}{}", &whole[..20])).unwrap();
        let read = newest(dir.path(), "a").unwrap();
        assert!(read.used.memory_peak_bytes == 7 && read.seconds >= 1.0, "{read:?}");
    }
}
