//! Where one change stands, from what was recorded of it (`provable show change`).
//!
//! A change to a repository makes things due, and each moves through the same stages: its
//! checks are proved, on each system the target asks; a gate admits the commit; the
//! target's channel names it; the repositories that take it do so through their own
//! gates; and the machines that deploy it run it. Each stage leaves a record, and those
//! records were read one command at a time: the admission by `evidence`, the takes by
//! `taken`, what a machine deploys by `status`. This reads them together for one commit and
//! says of each stage whether it is done, waits on something named, or is held and why.
//!
//! Nothing is run and nothing is judged again. What another machine deploys is in no
//! record this machine has: it is asked for its own `provable status --json`, when the
//! caller names it, and what it says is read as that machine's word.

use crate::brought::{Brought, Fetched};
use crate::git::{git, is_after, short};
use crate::take::{Differed, differed_said};
use provable_records::{DirectoryStore, Name};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

pub const SCHEMA: &str = "provable.change.v2";

/// The key a repository's word is taken by, as this state folder first saw it sign:
/// `takers/<digest of its address>.json`. Written once, when what the repository says of
/// its takes is first read with no key given; after that only that key's word is read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct TakerKey {
    pub address: String,
    /// An SSH public key line.
    pub key: String,
    pub at: String,
}

impl provable_records::Schema for TakerKey {
    const SCHEMA: &'static str = "provable.taker.v1";
}
/// How many of the channel's newest moves are read to find the one that names a commit.
pub const CHANNEL_MOVES: usize = 500;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Done,
    /// Not there yet, and nothing has refused it.
    Waiting,
    /// Something said no, and says why.
    Held,
    /// No record here says, and all that was asked answered.
    #[default]
    NotSeen,
    /// Something asked gave no answer, and why: this says nothing of the change.
    Unread,
}

impl State {
    pub(crate) fn word(self) -> &'static str {
        match self {
            State::Done => "done",
            State::Waiting => "waiting",
            State::Held => "held",
            State::NotSeen => "not seen",
            State::Unread => "could not look",
        }
    }

    /// Whether looking again may say more: a change that is done or held will not move by
    /// itself, and one nothing asked says anything of has nothing to wait for.
    pub fn unsettled(self) -> bool {
        matches!(self, State::Waiting | State::Unread)
    }
}

/// A deployment and the commit it wants, as its machine says.
struct Wants {
    machine: String,
    name: String,
    target: String,
    commit: String,
    in_place: bool,
    at: Option<String>,
    outcome: Option<String>,
    why: Option<String>,
}

/// One thing a stage is made of: a system's checks, a repository's take, a machine's
/// deployment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Part {
    pub who: String,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// For a deployment that follows another channel than the one asked of: whose.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub follows: Option<Follows>,
    /// For a take: where the whole of what is known of it is, its record or the ref that says
    /// it, with the machine or the repository that has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    pub said: String,
}

/// The channel a deployment follows, which says the rest of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Follows {
    /// Another repository's, whose commit brings this one.
    Repository(String),
    /// Another target's, of this repository.
    Target(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Stage {
    pub stage: &'static str,
    pub state: State,
    pub said: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub schema: &'static str,
    pub target: String,
    pub commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// `held` when any stage is, else `waiting` when any is, else `unread` when a part of
    /// any could not be looked at, else `done`.
    pub stands: State,
    pub stages: Vec<Stage>,
}

/// What to read a change from.
pub struct Asked<'a> {
    /// The repository's checkout, its state folder, and the target.
    pub repository: &'a Path,
    pub state: &'a Path,
    pub target: &'a str,
    /// The commit, whole.
    pub commit: &'a str,
    /// The machine's cache folder, which names the repositories that have run here, and
    /// its deployments' folder.
    pub cache: Option<&'a Path>,
    pub deploy: Option<&'a Path>,
    /// Each other machine asked, by the name it was asked by, with its status document or
    /// why it gave none.
    pub machines: &'a [(String, Result<serde_json::Value, String>)],
    /// Each repository asked for what it says of its own takes (its taken refs): a
    /// folder, or an address Git fetches.
    pub takers: &'a [String],
    /// The SSH public keys one of which must have signed what a repository asked says of
    /// a take, for it to be read; with none, it is read unchecked.
    pub signed_by: &'a [String],
    /// The repositories this machine's file says follow this one, each asked as one of
    /// `takers` is, and each by the keys the file gives for it.
    pub declared: &'a [crate::machine::Taker],
    /// What each of the repository's Git remotes says its channels are ([`published`]). The
    /// checkout's own refs say only what was published from here, or fetched since.
    pub channels: &'a [Published],
    /// The checkouts already asked to fetch in this look.
    pub fetched: &'a Fetched,
}

/// The channels a Git remote of the repository has.
pub struct Published {
    /// The remote's name.
    pub remote: String,
    /// Each target with the ref here that its channel was read into, or why none was read.
    pub channels: Result<Vec<(String, String)>, String>,
}

/// Ask each Git remote of `repository` for its channels.
pub fn published(repository: &Path) -> Vec<Published> {
    git(repository, &["remote"])
        .unwrap_or_default()
        .lines()
        .map(|remote| Published {
            remote: remote.to_owned(),
            channels: crate::channel::channels_of(repository, remote),
        })
        .collect()
}

/// The ref whose moves say what `target`'s channel is: the checkout's own, or a remote's
/// unless that is behind it.
fn furthest(repository: &Path, target: &str, channels: &[Published]) -> String {
    let own = crate::channel::reference(target);
    let mut furthest = own.clone();
    for (_, theirs) in channels
        .iter()
        .filter_map(|published| published.channels.as_ref().ok())
        .flatten()
        .filter(|(of, _)| of == target)
    {
        if !is_after(repository, theirs, &furthest) {
            furthest = theirs.clone();
        }
    }
    furthest
}

/// The commits `target`'s channel has named, as its remotes and this checkout have it, newest
/// first.
pub fn admitted(repository: &Path, target: &str) -> Vec<String> {
    named(repository, target, &published(repository))
}

/// As [`admitted`], with what its remotes said.
pub fn named(repository: &Path, target: &str, channels: &[Published]) -> Vec<String> {
    let reference = furthest(repository, target, channels);
    let moves = moves(repository, target, &reference).unwrap_or_default();
    moves.into_iter().map(|(_, _, admitted)| admitted).collect()
}

/// The remotes that have a channel of `target` and have not the move this checkout's own is
/// at: what that move says is known here alone.
fn only_here<'a>(repository: &Path, target: &str, channels: &'a [Published]) -> Vec<&'a str> {
    let own = crate::channel::reference(target);
    channels
        .iter()
        .filter(|published| {
            published.channels.as_ref().is_ok_and(|channels| {
                channels
                    .iter()
                    .any(|(of, theirs)| of == target && !is_after(repository, &own, theirs))
            })
        })
        .map(|published| published.remote.as_str())
        .collect()
}

fn json(file: &Path) -> Option<serde_json::Value> {
    fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

fn sorted(folder: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
}

/// The moves `reference`, a channel of `target`, holds, newest first: each move's commit,
/// when it was made, and the commit it names as admitted. A gate writes a move's subject as
/// `<target> at <commit>`.
fn moves(repository: &Path, target: &str, reference: &str) -> Result<Vec<(String, String, String)>, String> {
    let limit = CHANNEL_MOVES.to_string();
    let log = git(
        repository,
        &["log", "-n", &limit, "--format=%H%x09%cI%x09%s", reference, "--"],
    )?;
    let prefix = format!("{target} at ");
    Ok(log
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let (channel, at, subject) = (fields.next()?, fields.next()?, fields.next()?);
            let admitted = subject.strip_prefix(&prefix)?;
            Some((channel.to_owned(), at.to_owned(), admitted.to_owned()))
        })
        .collect())
}

/// Where `other` is beside `commit` among the commits the channel has named, newest first:
/// the same, after it, before it, or not one the channel named.
#[derive(PartialEq)]
enum Beside {
    Same,
    After,
    Before,
    Elsewhere,
}

fn beside(order: &[&str], commit: &str, other: &str) -> Beside {
    let at = |wanted: &str| order.iter().position(|named| *named == wanted);
    match (at(commit), at(other)) {
        _ if commit == other => Beside::Same,
        (Some(this), Some(that)) if that < this => Beside::After,
        (Some(_), Some(_)) => Beside::Before,
        // A commit the channel has not named yet is newer than any it has.
        (None, Some(_)) => Beside::Before,
        _ => Beside::Elsewhere,
    }
}

/// A deployment's standing with a commit beside the change's: `theirs` is the commit it
/// wants, `in_place` whether that runs, and `outcome` and `why` its latest attempt's when it
/// does not (`provable status`, a deployment's `waiting`).
fn deployed(
    order: &[&str],
    commit: &str,
    theirs: &str,
    in_place: bool,
    outcome: Option<&str>,
    why: Option<&str>,
) -> Option<(State, String)> {
    let which = match beside(order, commit, theirs) {
        Beside::Elsewhere => return None,
        Beside::Before => return Some((State::Waiting, format!("still wants {}", short(theirs)))),
        Beside::Same => String::new(),
        Beside::After => format!(" a later commit, {}", short(theirs)),
    };
    let why = why.unwrap_or("it said nothing");
    Some(match (in_place, outcome) {
        (true, _) if which.is_empty() => (State::Done, "runs it".to_owned()),
        (true, _) => (State::Done, format!("runs{which}")),
        (false, Some("held")) => (State::Held, format!("holds{which} for approval: {why}")),
        (false, Some("failed")) => (State::Held, format!("failed to put{which} in place: {why}")),
        (false, Some(_)) => (State::Waiting, format!("wants{which} and waits: {why}")),
        (false, None) => (State::Waiting, format!("wants{which} and has not tried it")),
    })
}

/// A take's standing with a commit beside the change's, by the name of how it `ended`.
fn standing(order: &[&str], commit: &str, theirs: &str, ended: &str, said: &str) -> Option<(State, String)> {
    let beside = beside(order, commit, theirs);
    if matches!(beside, Beside::Same | Beside::After) && crate::take::tried_again(ended) {
        return Some((State::Waiting, format!("it came to nothing and is tried again: {said}")));
    }
    match (beside, ended == "admitted") {
        (Beside::Same, true) => Some((State::Done, said.to_owned())),
        (Beside::Same, false) => Some((State::Held, said.to_owned())),
        (Beside::After, true) => Some((State::Done, format!("stands on a later commit, {}", short(theirs)))),
        (Beside::After, false) => Some((
            State::Held,
            format!("held at a later commit, {}: {said}", short(theirs)),
        )),
        (Beside::Before, _) => Some((State::Waiting, format!("still at {}", short(theirs)))),
        (Beside::Elsewhere, _) => None,
    }
}

fn of(parts: &[Part]) -> State {
    let any = |state: State| parts.iter().any(|part| part.state == state);
    if any(State::Held) {
        State::Held
    } else if any(State::Waiting) {
        State::Waiting
    } else if any(State::Unread) {
        State::Unread
    } else if any(State::Done) {
        State::Done
    } else {
        State::NotSeen
    }
}

fn counted(parts: &[Part], what: &str) -> String {
    let count = |state: State| parts.iter().filter(|part| part.state == state).count();
    let mut said = vec![];
    for state in [State::Done, State::Waiting, State::Held, State::Unread, State::NotSeen] {
        if count(state) > 0 {
            said.push(format!("{} {}", count(state), state.word()));
        }
    }
    format!("{what}: {}", said.join(", "))
}

/// Where the change `asked` names stands.
pub fn change(asked: &Asked) -> Change {
    let commit = asked.commit;
    let subject = git(asked.repository, &["log", "-1", "--format=%s", commit])
        .ok()
        .map(|subject| subject.trim().to_owned())
        .filter(|subject| !subject.is_empty());
    let admissions: Vec<serde_json::Value> = sorted(&asked.state.join("admissions").join(asked.target).join(commit))
        .iter()
        .filter_map(|file| json(file))
        .collect();
    let newest = admissions.last();
    let read = furthest(asked.repository, asked.target, asked.channels);
    let without = match read == crate::channel::reference(asked.target) {
        true => only_here(asked.repository, asked.target, asked.channels),
        false => vec![],
    };
    let moves = moves(asked.repository, asked.target, &read);
    let mut order: Vec<&str> = moves
        .as_ref()
        .map(|moves| moves.iter().map(|(_, _, admitted)| admitted.as_str()).collect())
        .unwrap_or_default();
    // Whether Git says `one` is `other` or comes before it; none when it has not both, which
    // is no answer.
    let before = |one: &str, other: &str| crate::git::comes_after(asked.repository, one, other);
    let named = order.contains(&commit);
    let passed_over = !named && order.first().is_some_and(|names| before(commit, names) == Some(true));
    // One passed over has its place all the same: whoever runs a commit named after it has
    // what it brings.
    if passed_over {
        let after = order.iter().take_while(|names| before(commit, names) == Some(true));
        let place = after.count();
        order.insert(place, commit);
    }

    // Proved: each system's checks, as the newest admission found them, with what any
    // gate of this commit waited for from that system.
    let mut systems: BTreeMap<String, (usize, usize, usize, Option<String>)> = BTreeMap::new();
    for requirement in newest
        .and_then(|admission| admission["requirements"].as_array())
        .into_iter()
        .flatten()
        .filter(|requirement| requirement["kind"] == "check")
    {
        let system = requirement["system"].as_str().unwrap_or_default().to_owned();
        let (met, all, taken, why) = systems.entry(system).or_default();
        *all += 1;
        *met += usize::from(requirement["met"] == true);
        *taken += usize::from(requirement["signed_by"].is_string());
        if requirement["met"] != true && why.is_none() {
            *why = Some(format!(
                "{}: {}",
                requirement["name"].as_str().unwrap_or_default(),
                requirement["why"].as_str().unwrap_or("it does not say why")
            ));
        }
    }
    let waited = |system: &str| -> Option<String> {
        admissions
            .iter()
            .flat_map(|admission| admission["waited"].as_array().into_iter().flatten())
            .filter(|wait| wait["system"] == system)
            .map(|wait| {
                let seconds = wait["seconds"].as_u64().unwrap_or(0);
                let what = wait["what"].as_str().unwrap_or("its part");
                match (wait["met"] == true, wait["said"].as_str()) {
                    (true, _) => format!("after waiting {seconds}s for its {what}"),
                    (false, Some(said)) => format!("waited {seconds}s for its {what}, and it said: {said}"),
                    (false, None) => format!("waited {seconds}s for its {what}, which did not come"),
                }
            })
            .next_back()
    };
    let proved: Vec<Part> = systems
        .iter()
        .map(|(system, (met, all, taken, why))| {
            let mut said = format!("{met} of {all} checks");
            if *taken > 0 {
                said.push_str(&format!(", {taken} taken signed from another machine"));
            }
            if let Some(waited) = waited(system) {
                said.push_str(&format!(", {waited}"));
            }
            if let Some(why) = why {
                said.push_str(&format!("; {why}"));
            }
            Part {
                who: system.clone(),
                state: if met == all { State::Done } else { State::Waiting },
                said,
                ..Default::default()
            }
        })
        .collect();
    let proved = match newest {
        None => Stage {
            stage: "proved",
            state: State::NotSeen,
            said: match named {
                true => "the gate that admitted it is elsewhere, and its record with it".into(),
                false => "no gate here has judged this commit".into(),
            },
            parts: vec![],
        },
        Some(_) if proved.is_empty() => Stage {
            stage: "proved",
            state: State::NotSeen,
            said: "the target requires no check".into(),
            parts: vec![],
        },
        Some(_) => Stage {
            stage: "proved",
            state: of(&proved),
            said: counted(&proved, "systems"),
            parts: proved,
        },
    };

    // Admitted: the newest gate's answer, and what the commit's claims came to.
    let claims: Option<String> = crate::claims::newest(asked.state, commit).and_then(|judgement| {
        let said: Vec<String> = judgement
            .judged
            .iter()
            .map(|claim| format!("{} {}", claim.kind, claim.bearing.words()))
            .collect();
        (!said.is_empty()).then(|| format!("claims: {}", said.join(", ")))
    });
    let admitted = match newest {
        // The channel names only what a gate admitted.
        None if named => Stage {
            stage: "admitted",
            state: State::Done,
            said: "by a gate elsewhere, since the channel names it".into(),
            parts: vec![],
        },
        None if passed_over => Stage {
            stage: "admitted",
            state: State::NotSeen,
            said: "not judged here, and the channel is past it".into(),
            parts: vec![],
        },
        None => Stage {
            stage: "admitted",
            state: State::Waiting,
            said: format!(
                "not judged here yet: `provable admit {}` judges it and says what it waits on",
                asked.target
            ),
            parts: vec![],
        },
        Some(admission) if admission["admitted"] == true => Stage {
            stage: "admitted",
            state: State::Done,
            said: [
                Some(format!("at {}", admission["at"].as_str().unwrap_or("a time not said"))),
                claims,
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("; "),
            parts: vec![],
        },
        Some(admission) => {
            let unmet: Vec<String> = admission["requirements"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|requirement| requirement["met"] != true)
                .map(|requirement| {
                    format!(
                        "{} {}",
                        requirement["kind"].as_str().unwrap_or_default(),
                        requirement["name"].as_str().unwrap_or_default()
                    )
                })
                .collect();
            Stage {
                stage: "admitted",
                state: State::Held,
                said: format!(
                    "the newest gate, at {}, did not admit it: {} unmet ({}{})",
                    admission["at"].as_str().unwrap_or("a time not said"),
                    unmet.len(),
                    unmet.iter().take(3).cloned().collect::<Vec<_>>().join(", "),
                    if unmet.len() > 3 { ", …" } else { "" }
                ),
                parts: vec![],
            }
        }
    };

    // Published: the move of the target's channel that names it.
    let mut published = match &moves {
        Err(_) => Stage {
            stage: "published",
            state: State::NotSeen,
            said: format!("this repository has no channel for {}", asked.target),
            parts: vec![],
        },
        Ok(moves) => match moves.iter().find(|(_, _, admitted)| admitted == commit) {
            Some((channel, at, _)) => Stage {
                stage: "published",
                state: State::Done,
                said: [
                    Some(format!("the channel named it at {at} ({})", short(channel))),
                    crate::holds::newest(asked.state, asked.target, commit).map(|holds| holds.said()),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("; "),
                parts: vec![],
            },
            None => {
                let (state, said) = match moves.first() {
                    None => (State::Waiting, "the channel has named nothing".into()),
                    Some((_, _, names)) if passed_over => (
                        State::Done,
                        format!(
                            "the channel names a later commit, {}, and passed over this one",
                            short(names)
                        ),
                    ),
                    // A channel only moves forward, so it will not come to this commit.
                    Some((_, _, names)) if before(names, commit) == Some(false) => (
                        State::Held,
                        format!(
                            "the channel names {}, which this commit is not after, and a channel only moves forward: \
                             the branch was rewritten since, or this commit is on another",
                            short(names)
                        ),
                    ),
                    Some((_, _, names)) => (
                        State::Waiting,
                        format!("the channel names {}, and not this commit", short(names)),
                    ),
                };
                Stage {
                    stage: "published",
                    state,
                    said,
                    parts: vec![],
                }
            }
        },
    };

    // A move made in this checkout and pushed nowhere is no word to anyone who follows.
    if moves.is_ok() && !without.is_empty() {
        published.said = format!(
            "{}; that is this checkout's own channel, and {} has not its last move",
            published.said,
            without.join(" and ")
        );
    }

    // Until every remote has said what its channel is, one not seen to name it may.
    if published.state != State::Done {
        for (remote, why) in asked
            .channels
            .iter()
            .filter_map(|published| Some((&published.remote, published.channels.as_ref().err()?)))
        {
            published.state = State::Unread;
            published.said = format!("{}; {remote} may name it, but {why}", published.said);
        }
    }

    // Taken: each repository that has run on this machine and takes this one's commits,
    // by its own records; and those another machine says it has.
    let mut taken: Vec<Part> = vec![];
    let this = asked.repository.canonicalize().ok();
    for folder in asked.cache.map(crate::status::registered).unwrap_or_default() {
        if folder.canonicalize().ok() == this {
            continue;
        }
        let state = folder.join(".provable");
        for input in sorted(&state.join("takes")) {
            let Some(input) = input.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let records = crate::take::takes(&state, input);
            // Of this repository's commits: a take of one the channel named, or of this one.
            let ours = |taken: &str| taken == commit || order.contains(&taken);
            let Some(record) = records
                .iter()
                .rev()
                .find(|record| record.commit == commit)
                .or_else(|| records.iter().rev().find(|record| ours(&record.commit)))
            else {
                continue;
            };
            let ended = record.ended.name();
            let Some((mut stands, mut said)) = standing(&order, commit, &record.commit, ended, &record.said) else {
                continue;
            };
            let mut at = record.at.clone();
            // One going on is newer than any that ended.
            let trying = crate::take::open(&state, input).filter(|open| ours(&open.commit));
            if let Some(trying) = trying.filter(|_| stands != State::Done) {
                (stands, at) = (State::Waiting, trying.at);
                said.push_str(&format!(", and trying {}", short(&trying.commit)));
            }
            let whole = crate::take::recorded_as(record).map(|name| state.join(name.as_str()));
            taken.push(Part {
                who: folder.file_name().map_or_else(
                    || folder.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                ),
                state: stands,
                at: Some(at),
                said,
                record: whole
                    .ok()
                    .filter(|file| file.is_file())
                    .map(|file| file.display().to_string()),
                ..Default::default()
            });
        }
    }
    // And each repository asked: what it says of its own takes where its channel is
    // published, fetched and read as its word. This is seen from any machine that can read
    // the repository, where a take's record is seen only where the take ran.
    // Those named when asked, then those the machine's file names and the asking did not.
    let addresses: Vec<&String> = asked
        .takers
        .iter()
        .chain(
            asked
                .declared
                .iter()
                .map(|taker| &taker.repository)
                .filter(|address| !asked.takers.contains(address)),
        )
        .collect();
    for address in addresses {
        let declared: &[String] = asked
            .declared
            .iter()
            .find(|taker| &taker.repository == address)
            .map_or(&[], |taker| &taker.signed_by);
        let name = address.trim_end_matches('/').rsplit('/').next().unwrap_or(address);
        let name = name.trim_end_matches(".git");
        let refs = match crate::channel::taken_of(asked.repository, address) {
            Ok(refs) => refs,
            Err(why) => {
                taken.push(Part {
                    who: name.to_owned(),
                    state: State::Unread,
                    said: why,
                    ..Default::default()
                });
                continue;
            }
        };
        let said_by_it: Vec<(String, crate::channel::Took)> = refs
            .iter()
            .flat_map(|(_, reference)| crate::channel::taken_commits(asked.repository, reference))
            .collect();
        // Whose signature is asked for. The keys given, when any are. Else the keys this
        // machine's file names for the repository, when it names any. Else the key this
        // state folder remembers for the repository: the one that signed what it said the
        // first time it was read. Else, this being that first time, the key that signed
        // its newest word, which is remembered from now on. Whoever can push to a
        // repository can write its taken ref; only who holds the key can sign what is on
        // it, and after the first reading only that key's word is taken.
        let pin = Name::new(format!("takers/{}.json", provable_records::digest(address))).ok();
        let store = DirectoryStore::new(asked.state);
        let remembered: Option<TakerKey> = pin
            .as_ref()
            .and_then(|pin| provable_records::read::<TakerKey>(&store, pin).ok().flatten());
        let (keys, how) = if !asked.signed_by.is_empty() {
            (asked.signed_by.to_vec(), "signed")
        } else if !declared.is_empty() {
            // What the machine's file says is taken over what was first seen: it is said
            // by whoever keeps the machine, and a key first seen is only what was there.
            (declared.to_vec(), "signed by a key this machine names for it")
        } else if let Some(remembered) = &remembered {
            (vec![remembered.key.clone()], "signed by the key first seen")
        } else {
            let first = said_by_it.iter().find_map(|(at, _)| {
                let key = crate::channel::signer_of(asked.repository, at)?;
                crate::channel::signed_by(asked.repository, at, std::slice::from_ref(&key))
                    .unwrap_or(false)
                    .then_some(key)
            });
            match (first, &pin) {
                (Some(key), Some(pin)) => {
                    let _ = provable_records::create(
                        &store,
                        pin,
                        &TakerKey {
                            address: address.clone(),
                            key: key.clone(),
                            at: provable_steps::timestamp(std::time::SystemTime::now()),
                        },
                    );
                    (vec![key], "signed by a key first seen now")
                }
                _ => (vec![], "unchecked"),
            }
        };
        let checked = !keys.is_empty();
        let who = format!("{name}, as it says, {how}");
        let mut seen = false;
        let mut unsigned = 0;
        {
            // The newest word of this commit, else of another of this repository's, that is
            // signed as asked.
            let of_it = said_by_it.iter().filter(|(_, took)| took.commit == commit);
            let of_ours = said_by_it
                .iter()
                .filter(|(_, took)| took.commit != commit && order.contains(&took.commit.as_str()));
            let mut signed = of_it.chain(of_ours).filter(|(at, _)| {
                let signed = !checked || crate::channel::signed_by(asked.repository, at, &keys).unwrap_or(false);
                unsigned += usize::from(!signed);
                signed
            });
            if let Some((_, took)) = signed.next() {
                let mut words = took.ended.replace('_', " ");
                if !took.failed.is_empty() {
                    words.push_str(&format!(": {}", took.failed.join(", ")));
                }
                let differed: Vec<Differed> = took.differed.iter().map(Differed::from).collect();
                if let Some(differed) = differed_said(&differed, None) {
                    words.push_str(&format!("; {differed}"));
                }
                if let Some((state, said)) = standing(&order, commit, &took.commit, &took.ended, &words) {
                    seen = true;
                    taken.push(Part {
                        who: who.clone(),
                        state,
                        at: Some(took.at.clone()),
                        said,
                        record: Some(format!("{} of {address}", crate::channel::taken_reference(&took.input))),
                        ..Default::default()
                    });
                }
            }
        }
        if !seen {
            taken.push(Part {
                who,
                state: State::NotSeen,
                said: match (unsigned, &remembered) {
                    (0, _) => "it says nothing of a take of this repository's commits".into(),
                    (unsigned, Some(_)) if asked.signed_by.is_empty() && declared.is_empty() => format!(
                        "nothing it says of a take of this repository's commits is signed by the key first \
                         seen for it; {unsigned} unsigned or signed by another were not read (to take another \
                         key as its own, remove {})",
                        asked
                            .state
                            .join(pin.as_ref().map_or("takers", |pin| pin.as_str()))
                            .display()
                    ),
                    (unsigned, _) => format!(
                        "nothing it says of a take of this repository's commits is signed by a key given; \
                         {unsigned} unsigned or signed by another were not read"
                    ),
                },
                ..Default::default()
            });
        }
    }
    // Deployed: what this machine's deployments run, and what each machine asked says its
    // own do. A deployment is of this repository when the commit it wants is one of this
    // repository's, whichever of its targets it asks: a configuration's target is admitted
    // at the commit the branch's own target admitted. One that wants another repository's
    // commit is of this one too when that commit's lock brings one of ours.
    let mut running: Vec<Part> = vec![];
    let mut wants: Vec<Wants> = asked
        .deploy
        .map(crate::status::deployments)
        .unwrap_or_default()
        .into_iter()
        .map(|deployment| Wants {
            machine: "this machine".into(),
            name: deployment.name,
            target: deployment.target,
            commit: deployment.commit,
            in_place: deployment.in_place,
            at: deployment.wanted,
            outcome: deployment.waiting.outcome,
            why: deployment.waiting.why,
        })
        .collect();
    let mut answered: Vec<&String> = vec![];
    for (machine, said) in asked.machines {
        let status = match said {
            Ok(status) => status,
            Err(why) => {
                running.push(Part {
                    who: machine.clone(),
                    state: State::Unread,
                    said: format!("it gave no status: {why}"),
                    ..Default::default()
                });
                continue;
            }
        };
        answered.push(machine);
        for deployment in status["machine"]["deploying"].as_array().into_iter().flatten() {
            let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
            let Some(theirs) = text(&deployment["commit"]) else {
                continue;
            };
            wants.push(Wants {
                machine: machine.clone(),
                name: text(&deployment["name"]).unwrap_or_else(|| "a deployment".into()),
                target: text(&deployment["target"]).unwrap_or_else(|| asked.target.to_owned()),
                commit: theirs,
                in_place: deployment["in_place"] == true,
                at: text(&deployment["wanted"]),
                outcome: text(&deployment["waiting"]["outcome"]),
                why: text(&deployment["waiting"]["why"]),
            });
        }
        for repository in status["repositories"].as_array().into_iter().flatten() {
            for take in repository["takes"].as_array().into_iter().flatten() {
                let (Some(theirs), Some(ended)) = (take["commit"].as_str(), take["ended"].as_str()) else {
                    continue;
                };
                let said = take["said"].as_str().unwrap_or_default();
                if let Some((state, said)) = standing(&order, commit, theirs, ended, said) {
                    let folder = repository["folder"].as_str().unwrap_or("a repository");
                    taken.push(Part {
                        who: format!("{machine}: {}", folder.rsplit('/').next().unwrap_or(folder)),
                        state,
                        at: take["at"].as_str().map(str::to_owned),
                        said,
                        record: Some(format!("the takes of {folder}, on {machine}")),
                        ..Default::default()
                    });
                }
            }
        }
    }
    // Those that want no commit the channel named: another repository's, unless this one
    // has it.
    let foreign: std::collections::BTreeSet<String> = wants
        .iter()
        .filter(|wants| beside(&order, commit, &wants.commit) == Beside::Elsewhere)
        .map(|wants| wants.commit.clone())
        .filter(|theirs| !crate::git::has(asked.repository, theirs))
        .collect();
    let folders: Vec<PathBuf> = asked
        .cache
        .map(crate::status::registered)
        .unwrap_or_default()
        .into_iter()
        .filter(|folder| folder.canonicalize().ok() != this)
        .collect();
    let ours = |locked: &str| -> Option<String> {
        if locked == commit || order.contains(&locked) {
            return Some(locked.to_owned());
        }
        let moves = moves.as_ref().ok()?;
        moves
            .iter()
            .find(|(channel, _, _)| channel == locked)
            .map(|(_, _, admitted)| admitted.clone())
    };
    let brought = match foreign.is_empty() {
        true => BTreeMap::new(),
        false => crate::brought::brought(&folders, &foreign, &ours, asked.fetched),
    };
    // What is said once of several: the deployments of one machine that stand alike by one
    // commit of another repository, or whose commit could not be told.
    let mut alike: Vec<(Part, String, Vec<String>)> = vec![];
    let mut unknown: BTreeMap<&str, (Vec<&str>, Option<&str>)> = BTreeMap::new();
    for wants in &wants {
        let stands = |theirs: &str| {
            deployed(
                &order,
                commit,
                theirs,
                wants.in_place,
                wants.outcome.as_deref(),
                wants.why.as_deref(),
            )
        };
        let named = match wants.target == asked.target {
            true => wants.name.clone(),
            false => format!("{} (target {})", wants.name, wants.target),
        };
        if let Some((state, said)) = stands(&wants.commit) {
            running.push(Part {
                follows: (wants.target != asked.target).then(|| Follows::Target(wants.target.clone())),
                who: format!("{}: {named}", wants.machine),
                state,
                at: wants.at.clone(),
                said,
                ..Default::default()
            });
            continue;
        }
        match brought.get(&wants.commit) {
            None | Some(Brought::Nothing) => {}
            Some(Brought::Ours { commit: theirs, by }) => {
                let Some((state, said)) = stands(theirs) else {
                    continue;
                };
                let part = Part {
                    follows: Some(Follows::Repository(by.clone())),
                    who: String::new(),
                    state,
                    at: None,
                    said: format!("{said}, by {by} at {}", short(&wants.commit)),
                    ..Default::default()
                };
                match alike
                    .iter_mut()
                    .find(|(one, machine, _)| *one == part && *machine == wants.machine)
                {
                    Some((_, _, names)) => names.push(named),
                    None => alike.push((part, wants.machine.clone(), vec![named])),
                }
            }
            Some(Brought::Nowhere) => unknown.entry(&wants.machine).or_default().0.push(&wants.name),
            Some(Brought::Unread(why)) => {
                let (names, unread) = unknown.entry(&wants.machine).or_default();
                names.push(&wants.name);
                *unread = Some(why);
            }
        }
    }
    running.extend(alike.into_iter().map(|(part, machine, names)| Part {
        who: format!("{machine}: {}", names.join(", ")),
        ..part
    }));
    for machine in answered
        .into_iter()
        .filter(|machine| !unknown.contains_key(machine.as_str()))
    {
        if !running.iter().any(|part| {
            part.who
                .strip_prefix(machine.as_str())
                .is_some_and(|rest| rest.starts_with(": "))
        }) {
            running.push(Part {
                who: machine.clone(),
                state: State::NotSeen,
                said: "no deployment there is known to want a commit of this repository".into(),
                ..Default::default()
            });
        }
    }
    for (machine, (names, unread)) in unknown {
        running.push(Part {
            who: machine.to_owned(),
            state: match unread {
                Some(_) => State::Unread,
                None => State::NotSeen,
            },
            said: match unread {
                Some(why) => format!("what brings {} is not known: {why}", names.join(", ")),
                None => format!("no repository here has the commit wanted by {}", names.join(", ")),
            },
            ..Default::default()
        });
    }
    // A repository may be heard twice, by its take's record here and by its own word: it is
    // one repository, standing as the worse of the two says, and as either says when the
    // other has not seen or could not be asked.
    let mut each: BTreeMap<&str, State> = BTreeMap::new();
    for part in &taken {
        let rank = |state: State| match state {
            State::Held => 4,
            State::Waiting => 3,
            State::Done => 2,
            State::Unread => 1,
            State::NotSeen => 0,
        };
        let name = part.who.split(", as it says").next().unwrap_or(&part.who);
        let stands = each.entry(name).or_insert(part.state);
        if rank(part.state) > rank(*stands) {
            *stands = part.state;
        }
    }
    let once: Vec<Part> = each
        .into_iter()
        .map(|(who, state)| Part {
            who: who.to_owned(),
            state,
            ..Default::default()
        })
        .collect();
    let taken = Stage {
        stage: "taken",
        state: of(&once),
        said: match once.is_empty() {
            true => "no repository seen here takes this one's commits".into(),
            false => counted(&once, "repositories"),
        },
        parts: taken,
    };
    let deployed = Stage {
        stage: "deployed",
        state: of(&running),
        said: match running.is_empty() {
            true => "no deployment seen here wants this repository's commits; another machine is asked with --machine"
                .into(),
            false => counted(&running, "deployments"),
        },
        parts: running,
    };

    let stages = vec![proved, admitted, published, taken, deployed];
    Change {
        schema: SCHEMA,
        target: asked.target.to_owned(),
        commit: commit.to_owned(),
        subject,
        stands: of(&stages
            .iter()
            .map(|stage| Part {
                state: stage.state,
                ..Default::default()
            })
            .collect::<Vec<_>>()),
        stages,
    }
}

/// The lines for a person.
pub fn said(change: &Change) -> Vec<String> {
    let mut lines = vec![format!(
        "change {} of {}: {}",
        short(&change.commit),
        change.target,
        change
            .subject
            .as_deref()
            .unwrap_or("a commit this repository does not have")
    )];
    for stage in &change.stages {
        lines.push(format!(
            "  {:9}  {:14}  {}",
            stage.stage,
            stage.state.word(),
            stage.said
        ));
        for part in &stage.parts {
            lines.push(format!(
                "             {:14}  {}: {}{}",
                part.state.word(),
                part.who,
                part.said,
                part.at.as_deref().map(|at| format!(" ({at})")).unwrap_or_default()
            ));
        }
    }
    let first = |state: State| change.stages.iter().find(|stage| stage.state == state);
    lines.push(match change.stands {
        State::Held => format!(
            "stands: held at {}",
            first(State::Held).map_or("a stage", |stage| stage.stage)
        ),
        State::Waiting => format!(
            "stands: waiting at {}",
            first(State::Waiting).map_or("a stage", |stage| stage.stage)
        ),
        State::Unread => format!(
            "stands: not known: part of {} could not be looked at, and nothing seen waits or is held",
            first(State::Unread).map_or("a stage", |stage| stage.stage)
        ),
        State::Done => "stands: done, as far as the records here and the machines asked say".into(),
        State::NotSeen => "stands: no record here says anything of it".into(),
    });
    lines
}

/// The lines of `after` that `before` did not have: what a wait says as it goes, so that
/// what it sees change, and a look that fails, is said when it happens.
pub fn moved(before: &Change, after: &Change) -> Vec<String> {
    let known = said(before);
    said(after).into_iter().filter(|line| !known.contains(line)).collect()
}

/// The newest `count` commits of the repository's history from its checked-out commit: the
/// changes a board shows, newest first.
pub fn recent(repository: &Path, count: usize) -> Vec<String> {
    let limit = count.to_string();
    git(
        repository,
        &["log", "-n", &limit, "--first-parent", "--format=%H", "HEAD"],
    )
    .unwrap_or_default()
    .lines()
    .map(str::to_owned)
    .collect()
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A page that shows `changes`, one to a row, and each stage in a column: whether it is
/// done, waits or is held, what it said, and each part of it. One file that needs nothing
/// else: no script, no address it loads from, light or dark as the reader's system is.
pub fn board(changes: &[Change], of: &str, at: &str) -> String {
    let class = |state: State| match state {
        State::Done => "done",
        State::Waiting => "waiting",
        State::Held => "held",
        State::NotSeen => "unseen",
        State::Unread => "unread",
    };
    let mut rows = String::new();
    for change in changes {
        rows.push_str(&format!(
            "<tr><th scope=\"row\"><span class=\"chip {}\">{}</span><p class=\"subject\">{}</p><p class=\"id\">{}</p></th>",
            class(change.stands),
            change.stands.word(),
            escaped(change.subject.as_deref().unwrap_or("a commit this repository does not have")),
            escaped(short(&change.commit)),
        ));
        for stage in &change.stages {
            rows.push_str(&format!(
                "<td><span class=\"chip {}\">{}</span><p class=\"said\">{}</p>",
                class(stage.state),
                stage.state.word(),
                escaped(&stage.said)
            ));
            if !stage.parts.is_empty() {
                rows.push_str("<ul>");
                for part in &stage.parts {
                    rows.push_str(&format!(
                        "<li><span class=\"dot {}\"></span><b>{}</b> {}</li>",
                        class(part.state),
                        escaped(&part.who),
                        escaped(&part.said)
                    ));
                }
                rows.push_str("</ul>");
            }
            rows.push_str("</td>");
        }
        rows.push_str("</tr>\n");
    }
    let stages: String = ["proved", "admitted", "published", "taken", "deployed"]
        .iter()
        .map(|stage| format!("<th scope=\"col\">{stage}</th>"))
        .collect();
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Where each change stands: {of}</title>
<style>
:root {{ --bg:#f3f5f6; --surface:#fff; --ink:#14202b; --soft:#4a5864; --line:#d3dadf;
  --done:#1e6b45; --done-bg:#e2f2e8; --waiting:#8a5a00; --waiting-bg:#fbefd2; --held:#a32a1f; --held-bg:#fbe4e1; }}
@media (prefers-color-scheme: dark) {{ :root {{ --bg:#111a22; --surface:#18242f; --ink:#edf1f3; --soft:#a9b8c3; --line:#2e3f4d;
  --done:#7fd3a2; --done-bg:#163526; --waiting:#e6b450; --waiting-bg:#33290f; --held:#f29a8f; --held-bg:#3d1b17; color-scheme:dark; }} }}
body {{ margin:0; padding:24px 16px 48px; background:var(--bg); color:var(--ink); font:14px/1.45 system-ui, sans-serif; }}
h1 {{ font-size:1.4rem; margin:0 0 4px; }}
.lede {{ color:var(--soft); margin:0 0 20px; max-width:80ch; }}
.frame {{ overflow-x:auto; background:var(--surface); border:1px solid var(--line); border-radius:10px; }}
table {{ border-collapse:collapse; width:100%; min-width:1100px; }}
th, td {{ text-align:left; vertical-align:top; padding:10px 12px; border-bottom:1px solid var(--line); font-weight:normal; }}
thead th {{ font-size:.75rem; letter-spacing:.06em; text-transform:uppercase; color:var(--soft); font-weight:600; }}
tr:last-child th, tr:last-child td {{ border-bottom:none; }}
tbody th {{ min-width:230px; max-width:300px; }}
p {{ margin:4px 0 0; }}
.subject {{ font-weight:600; }}
.id {{ font-family:ui-monospace, Menlo, monospace; font-size:.8rem; color:var(--soft); }}
.said {{ font-size:.82rem; color:var(--soft); overflow-wrap:anywhere; }}
ul {{ margin:6px 0 0; padding:0; list-style:none; font-size:.8rem; }}
li {{ margin-top:4px; overflow-wrap:anywhere; }}
.chip {{ display:inline-block; border-radius:999px; padding:1px 9px; font-size:.75rem; font-weight:600; white-space:nowrap; }}
.dot {{ display:inline-block; width:8px; height:8px; border-radius:50%; margin-right:6px; }}
.done {{ color:var(--done); background:var(--done-bg); }} .dot.done {{ background:var(--done); }}
.waiting {{ color:var(--waiting); background:var(--waiting-bg); }} .dot.waiting {{ background:var(--waiting); }}
.held {{ color:var(--held); background:var(--held-bg); }} .dot.held {{ background:var(--held); }}
.unseen {{ color:var(--soft); border:1px dashed var(--line); }} .dot.unseen {{ background:var(--line); }}
.unread {{ color:var(--ink); border:1px dashed var(--ink); }} .dot.unread {{ background:var(--ink); }}
</style>
</head>
<body>
<h1>Where each change stands</h1>
<p class="lede">{of}, as its records and the machines and repositories asked said at {at}. One row a change, newest first; each column a stage every change goes through. Written by <code>provable show board</code>, which runs nothing.</p>
<div class="frame"><table>
<thead><tr><th scope="col">change</th>{stages}</tr></thead>
<tbody>
{rows}</tbody>
</table></div>
</body>
</html>
"#,
        of = escaped(of),
        at = escaped(at),
    )
}
