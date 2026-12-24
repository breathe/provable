//! What a step's command came to, from how it ended and what it generated: judged before its
//! pass is kept.

use crate::{Entry, Manifest};

/// How a command was seen to end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ending {
    /// Its exit code; none when a signal ended it.
    pub exit_code: Option<i32>,
    /// Whether every process it started is gone.
    pub gone: bool,
    /// Why it was stopped, when it did not end by itself.
    pub stopped: Option<Stopped>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    TimedOut,
    Interrupted,
}

/// That a command passed, once. Only this module makes one, so whoever keeps a pass has had
/// the command's end judged.
#[derive(Debug, PartialEq, Eq)]
pub struct MayKeep(());

#[derive(Debug, PartialEq, Eq)]
pub enum CameTo {
    Passed(MayKeep),
    /// It said that it could not observe now, by the exit code it declared for that: what it
    /// was to observe is not observed, which is neither a pass nor a failure.
    NotNow(i32),
    /// Processes it started could not be stopped, so what it is still doing is not known.
    LeftRunning,
    Stopped(Stopped),
    Failed,
}

/// What a command that ended so came to; `not_now` is the exit code it declared for "not
/// now".
pub fn judge_ending(ending: Ending, not_now: Option<i32>) -> CameTo {
    match ending {
        Ending { gone: false, .. } => CameTo::LeftRunning,
        Ending { stopped: Some(why), .. } => CameTo::Stopped(why),
        Ending {
            exit_code: Some(code), ..
        } if not_now == Some(code) => CameTo::NotNow(code),
        Ending { exit_code: Some(0), .. } => CameTo::Passed(MayKeep(())),
        Ending { .. } => CameTo::Failed,
    }
}

/// Why what a command generated is not what is committed.
#[derive(Debug, PartialEq, Eq)]
pub enum NotCommitted {
    /// It generated no file, so nothing was shown to be up to date.
    Nothing,
    /// It generated a symbolic link at this path, which cannot be compared as a file is.
    Link(String),
    /// The files at these paths are committed with other content, or not at all.
    Differs(Vec<String>),
}

/// The files a command `made`, when each is `committed` at the same path with the same
/// content.
pub fn judge_generated(made: &Manifest, committed: &Manifest) -> Result<Vec<String>, NotCommitted> {
    let mut files = vec![];
    let mut differs = vec![];
    for (path, entry) in &made.entries {
        let sha256 = match entry {
            Entry::Directory => continue,
            Entry::File { sha256, .. } => sha256,
            Entry::Link { .. } => return Err(NotCommitted::Link(path.clone())),
        };
        files.push(path.clone());
        if !matches!(committed.entries.get(path), Some(Entry::File { sha256: held, .. }) if held == sha256) {
            differs.push(path.clone());
        }
    }
    match (files.is_empty(), differs.is_empty()) {
        (true, _) => Err(NotCommitted::Nothing),
        (_, false) => Err(NotCommitted::Differs(differs)),
        _ => Ok(files),
    }
}
