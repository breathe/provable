//! What `provable admit` keeps of each attempt, so that whoever started one can learn what
//! came of it though both processes ended meanwhile (docs/design.md, The gate). The records
//! are `provable_steps::attempt`'s.

use crate::admit::{AdmitOptions, Ended as Ending, Step, admit_for};
use crate::channel::Published;
use crate::nix::{Land, Nix, Target, Turn};
use provable_records::{Created, DirectoryStore, Error, Schema};
use provable_steps::attempt::{self, Attempt, Began, Branch, Came, Channel, Ended, Has};
use provable_steps::timestamp;
use serde::Serialize;
use std::fs::TryLockError;
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;

/// `provable admit`: admit, as an attempt called `name`, or one named here. The commit lands on
/// `onto`, or where its target says. First, each earlier attempt on the target that was cut
/// short is settled. How it ended, as recorded; an error when none began.
pub fn admit(
    nix: &dyn Nix,
    options: &AdmitOptions,
    onto: Option<&Land>,
    name: Option<&str>,
    said: &mut dyn FnMut(Step),
) -> Result<Ended, String> {
    let state = &options.state;
    let mut open = None;
    let mut heard = Heard::default();
    let came = admit_for(
        nix,
        options,
        onto,
        &mut |target, onto, commit| {
            let (began, turn) = begin(state, (&options.target, target), onto, name, commit)?;
            if let Err(why) = settle(&options.flake, state, &options.target, &began.name) {
                eprintln!("provable admit: an earlier attempt could not be settled: {why}");
            }
            open = Some((began, turn.clone()));
            Ok(Some(turn))
        },
        &mut |step| {
            heard.step(&step);
            said(step)
        },
    );
    // The turn is held until the end is on record.
    let Some((began, _turn)) = open else {
        return Err(came.err().unwrap_or_else(|| "no attempt began".into()));
    };
    let ended = heard.end(came, &options.flake, &began);
    if let Err(why) = end(state, &began, &ended) {
        eprintln!(
            "provable admit: how the attempt {:?} ended is not recorded: {why}",
            began.name
        );
    }
    Ok(ended)
}

/// Begin an attempt to admit `commit`. A name is used once: the error says how the attempt
/// that has it stands.
fn begin(
    state: &Path,
    (target, declared): (&str, &Target),
    onto: Option<&Land>,
    name: Option<&str>,
    commit: &str,
) -> Result<(Began, Turn), String> {
    let now = SystemTime::now();
    let name = match name {
        Some(name) if name.contains('/') => return Err(format!("an attempt's name holds no '/': {name:?}")),
        Some(name) => name.to_owned(),
        None => crate::check::run_id(now),
    };
    let record = attempt::record(target, &name, "began.json").map_err(|e| e.to_string())?;
    match attempt::read(state, target, &name) {
        Ok(Some(before)) => {
            let of = match before.began.commit == commit {
                true => "this commit".to_owned(),
                false => format!("{}, and this is {commit}", before.began.commit),
            };
            return Err(format!(
                "the attempt {name:?} on {target} was made at {} for {of}; it {}. Another attempt takes another name",
                before.began.began,
                stands(&before)
            ));
        }
        Ok(None) => {}
        Err(error) => {
            return Err(format!(
                "the attempt {name:?} on {target} is there and cannot be read: {error}"
            ));
        }
    }
    let path = attempt::lock(state, target, &name);
    let at = |error: std::io::Error| format!("{}: {error}", path.display());
    std::fs::create_dir_all(path.parent().expect("it is in a folder")).map_err(at)?;
    let lock = std::fs::File::create(&path).map_err(at)?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(format!(
                "the attempt {name:?} on {target} is being begun by another process"
            ));
        }
        Err(TryLockError::Error(error)) => return Err(at(error)),
    }
    let began = Began {
        target: target.to_owned(),
        name,
        commit: commit.to_owned(),
        pid: std::process::id(),
        began: timestamp(now),
        channel: declared.has_channel().then(|| Channel {
            remote: declared.channel_remote.clone(),
            keys: declared.channel_keys.clone(),
        }),
        branch: onto.map(|land| Branch {
            remote: land.remote.clone(),
            branch: land.branch.clone(),
        }),
    };
    provable_records::create(&DirectoryStore::new(state), &record, &began).map_err(|e| format!("{record}: {e}"))?;
    Ok((began, Turn(Arc::new(lock))))
}

/// How an attempt stands, in a few words.
fn stands(attempt: &Attempt) -> String {
    match (&attempt.ended, &attempt.running) {
        (Some(ended), _) => format!("ended at {}: {}", ended.ended, ended.said),
        (None, Ok(true)) => format!("goes on (process {})", attempt.began.pid),
        (None, Ok(false)) => "was cut short before it said how it ended".to_owned(),
        (None, Err(why)) => format!("has no end on record, and {why}"),
    }
}

fn end(state: &Path, began: &Began, ended: &Ended) -> Result<Created, Error> {
    let record = attempt::record(&began.target, &began.name, "ended.json")?;
    provable_records::create(&DirectoryStore::new(state), &record, ended)
}

/// What an attempt's steps said, gathered as each ends.
#[derive(Default)]
struct Heard {
    runs: Vec<String>,
    /// What it fell short of, by name.
    short: Option<String>,
    admission: Option<String>,
    /// What the gate said of the channel and the branch, where that settles it.
    channel: Option<Has>,
    branch: Option<Has>,
}

impl Heard {
    fn step(&mut self, step: &Step) {
        match step {
            Step::OffLine { off, ends } => self.short = ends.then(|| off.said()),
            Step::Checked(report) => {
                self.runs.push(report.run.clone());
                // The builds may have ended first, and said what they fell short of.
                self.short = report.short_of().or(self.short.take());
            }
            Step::Built(built) => {
                self.runs.push(built.report.run.clone());
                self.short = self.short.take().or(built.report.short_of());
            }
            Step::Gated(report) => {
                self.short = report.unmet().or(report.unpublished());
                self.admission = Some(report.record.to_string());
                // A push that failed may have been made all the same: that is looked for.
                self.channel = match &report.channel {
                    Some(Ok(Published::Moved { .. } | Published::Unchanged { .. })) => Some(Has::Yes),
                    _ => None,
                };
                self.branch = matches!(report.landed, Some(Ok(_))).then_some(Has::Yes);
            }
        }
    }

    /// How the attempt ended, by what it heard and what `came` of it. Where one that would
    /// publish did not hear that a ref has the commit, the ref is looked at.
    fn end(self, came: Result<Ending, String>, flake: &Path, began: &Began) -> Ended {
        let (came, said) = match came {
            Ok(Ending::Admitted) => (Came::Admitted, "the gate admitted the commit".to_owned()),
            Ok(Ending::NotPublished) => (
                Came::NotPublished,
                "the gate admitted the commit, and its channel was not published or the commit not landed".into(),
            ),
            Ok(Ending::Refused) => (Came::Refused, "the gate did not admit the commit".into()),
            Ok(Ending::Checks) => (
                Came::ChecksFailed,
                "a check did not pass, so nothing was built or judged".into(),
            ),
            Ok(Ending::Builds) => (
                Came::BuildsFailed,
                "the build did not succeed, so nothing was judged".into(),
            ),
            Ok(Ending::OffLine) => (Came::OffLine, "the commit could not land, so nothing was run".into()),
            Ok(Ending::Interrupted) => (Came::Interrupted, "told to stop before the commit was judged".into()),
            Err(why) => (Came::Error, why),
        };
        let short = self.short.filter(|_| !matches!(came, Came::Error | Came::Interrupted));
        let (mut channel, mut branch) = (self.channel, self.branch);
        if matches!(came, Came::Admitted | Came::NotPublished | Came::Error) {
            channel = channel.or_else(|| has_channel(flake, began));
            branch = branch.or_else(|| has_branch(flake, began));
        }
        Ended {
            came,
            said: match short {
                Some(short) => format!("{said}: {short}"),
                None => said,
            },
            channel,
            branch,
            admission: self.admission,
            runs: self.runs,
            ended: timestamp(SystemTime::now()),
            settled_by: None,
        }
    }
}

/// Whether the channel `began` was to move has named its commit, as its remote says now.
fn has_channel(flake: &Path, began: &Began) -> Option<Has> {
    let Channel { remote, keys } = began.channel.as_ref()?;
    let named = crate::channel::has_named(flake, &began.target, &began.commit, remote.as_deref(), keys);
    Some(seen(began, "the channel", named))
}

/// Whether the branch `began` was to land on has its commit, as its remote says now.
fn has_branch(flake: &Path, began: &Began) -> Option<Has> {
    let Branch { remote, branch } = began.branch.as_ref()?;
    let there = crate::git::branch_has(flake, remote, branch, &began.commit);
    Some(seen(began, "the branch", there))
}

fn seen(began: &Began, what: &str, asked: Result<bool, String>) -> Has {
    match asked {
        Ok(true) => Has::Yes,
        Ok(false) => Has::No,
        Err(why) => {
            eprintln!(
                "provable: whether {what} of {} has {} could not be asked: {why}",
                began.target, began.commit
            );
            Has::Unknown
        }
    }
}

/// How an attempt that was cut short ended, by what its channel and its branch have now.
fn cut_short(flake: &Path, began: &Began, settled_by: Option<&str>) -> Ended {
    let (channel, branch) = (has_channel(flake, began), has_branch(flake, began));
    let mut said = "cut short before it said how it ended".to_owned();
    for (what, has) in [("the channel", channel), ("the branch", branch)] {
        said.push_str(&match has {
            Some(Has::Yes) => format!("; {what} has the commit"),
            Some(Has::No) => format!("; {what} does not have the commit"),
            Some(Has::Unknown) => format!("; {what} could not be asked"),
            None => continue,
        });
    }
    Ended {
        came: Came::CutShort,
        said,
        channel,
        branch,
        admission: None,
        runs: vec![],
        ended: timestamp(SystemTime::now()),
        settled_by: settled_by.map(str::to_owned),
    }
}

/// Settle each attempt on `target` that was cut short. One that cannot be asked stays open, for
/// the next to settle.
fn settle(flake: &Path, state: &Path, target: &str, by: &str) -> Result<(), String> {
    for open in attempt::all(state, target).map_err(|e| e.to_string())? {
        if open.ended.is_some() || open.running == Ok(true) {
            continue;
        }
        if let Err(why) = settle_one(flake, state, &open, by) {
            eprintln!(
                "provable admit: an earlier attempt, {:?}, stays open: {why}",
                open.began.name
            );
        }
    }
    Ok(())
}

/// How `open` ended. Where it was cut short that is looked for in what it moved, and recorded
/// as `by` found it. It is an error while a push of it may go on, and where its remote cannot
/// be asked: an end is written once.
fn settle_one(flake: &Path, state: &Path, open: &Attempt, by: &str) -> Result<Ended, String> {
    if let Some(ended) = &open.ended {
        return Ok(ended.clone());
    }
    if open.running.clone()? {
        return Err(format!("it goes on (process {})", open.began.pid));
    }
    let ended = cut_short(flake, &open.began, Some(by));
    if [ended.channel, ended.branch].contains(&Some(Has::Unknown)) {
        return Err(ended.said);
    }
    match end(state, &open.began, &ended) {
        Ok(_) => {
            eprintln!(
                "provable admit: an earlier attempt, {:?}, was {}",
                open.began.name, ended.said
            );
            Ok(ended)
        }
        // Another settled it in the same moment.
        Err(Error::Conflict { .. }) => attempt::read(state, &open.began.target, &open.began.name)
            .map_err(|e| e.to_string())?
            .and_then(|settled| settled.ended)
            .ok_or_else(|| "its end is there and cannot be read".into()),
        Err(why) => Err(why.to_string()),
    }
}

/// How the attempt `name` on `target` ended, for whoever made it a part of something of its
/// own and was cut short: what it began is waited for, and then it is settled. None when it
/// never began, so nothing of it moved anything.
pub fn settled(flake: &Path, state: &Path, target: &str, name: &str, by: &str) -> Result<Option<Ended>, String> {
    let read = || attempt::read(state, target, name).map_err(|e| format!("the attempt {name:?} on {target}: {e}"));
    let Some(mut open) = read()? else { return Ok(None) };
    if open.running == Ok(true) {
        let path = attempt::lock(state, target, name);
        std::fs::File::open(&path)
            .and_then(|lock| lock.lock_shared())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        open = read()?.ok_or_else(|| format!("the attempt {name:?} on {target} was there and is not"))?;
    }
    settle_one(flake, state, &open, by)
        .map(Some)
        .map_err(|why| format!("how the attempt {name:?} on {target} ended cannot be told: {why}"))
}

/// What `provable show attempt --json` prints.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Shown {
    pub began: Began,
    pub state: Stands,
    /// How it ended, whichever way. Of one cut short, what its channel and branch have now:
    /// looked for by this command, and not recorded by it.
    pub end: Option<Ended>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stands {
    Running,
    Ended,
    /// It has no end on record and nobody carries it on.
    CutShort,
}

impl Schema for Shown {
    const SCHEMA: &'static str = "provable.attempt_shown.v1";
}

impl Shown {
    /// For a person.
    pub fn said(&self) -> String {
        let Began {
            name, target, commit, ..
        } = &self.began;
        let stands = match (&self.end, self.state) {
            (Some(end), Stands::Ended) => format!("ended at {}: {}", end.ended, end.said),
            (Some(end), _) => format!("was {}", end.said),
            (None, _) => format!("goes on (process {})", self.began.pid),
        };
        format!(
            "{name} on {target}, of {commit}, began at {} and {stands}",
            self.began.began
        )
    }
}

/// The attempt `name` on `target`, or the newest; nothing when there is none.
pub fn show(flake: &Path, state: &Path, target: &str, name: Option<&str>) -> Result<Option<Shown>, String> {
    let found = match name {
        Some(name) => attempt::read(state, target, name),
        None => attempt::all(state, target).map(|mut all| all.pop()),
    };
    let Some(Attempt { began, ended, running }) = found.map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    let (state, end) = match (ended, running) {
        (Some(ended), _) => (Stands::Ended, Some(ended)),
        (None, Ok(true)) => (Stands::Running, None),
        (None, Ok(false)) => (Stands::CutShort, Some(cut_short(flake, &began, None))),
        (None, Err(why)) => return Err(format!("{} on {target} has no end on record, and {why}", began.name)),
    };
    Ok(Some(Shown { began, state, end }))
}
