//! What a step's command uses of the machine, kept while it runs and with its record.
//!
//! The supervisor reads it (`provable_supervise::Meter`); this writes down what it is told.
//! A command that runs for a second or more has a history: one line at its first second,
//! then one each second, then further apart as it goes on, so a run of an hour leaves some
//! hundreds of lines and no run leaves many. What it came to is in the step's record, for
//! every command that ran.

use provable_steps::output::{Reading, Usage};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// How long a command runs before its history begins, and the least between two lines.
const FROM: Duration = Duration::from_secs(1);
/// After a while, the next line comes when the command has run this part longer.
const PART: u32 = 60;

pub use provable_steps::runs::usage as file;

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

/// What a step's record says of it: the counts, or why there are none.
pub fn recorded(used: Option<&Usage>) -> serde_json::Value {
    match used {
        Some(used) => serde_json::to_value(used).expect("plain data"),
        None => serde_json::json!({ "unobserved": "the system showed none of its processes" }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use provable_steps::output::newest;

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
