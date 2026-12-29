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
use crate::detached::escaped;
use provable_judgement::{Admission, differed_said};
use provable_observation::admissions;
use provable_observation::channel::give_the_same;
use provable_records::{DirectoryStore, Name};
use provable_steps::short;
use provable_steps::take::Differed;
use provable_supervise::git::{git, is_after};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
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
    /// Why it is not verified though it is in place, when its verify command failed.
    unverified: Option<String>,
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
            channels: provable_observation::channel::channels_of(repository, remote),
        })
        .collect()
}

/// The ref whose moves say what `target`'s channel is: the checkout's own, or a remote's
/// unless that is behind it.
fn furthest(repository: &Path, target: &str, channels: &[Published]) -> String {
    let own = provable_observation::channel::reference(target);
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
    let own = provable_observation::channel::reference(target);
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

/// A move of a channel: its commit, when it was made, and the commit it names as admitted.
type Move = (String, String, String);

/// The moves `reference`, a channel of `target`, holds, newest first. A gate writes a move's
/// subject as `<target> at <commit>`.
fn moves(repository: &Path, target: &str, reference: &str) -> Result<Vec<Move>, String> {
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
/// the same, after it, before it but giving whoever uses it the same, before it, or not one
/// the channel named.
#[derive(PartialEq)]
enum Beside {
    Same,
    After,
    Alike,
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
/// wants, or the one of this repository's which that brings.
fn deployed(beside: Beside, theirs: &str, wants: &Wants) -> Option<(State, String)> {
    let which = match beside {
        Beside::Elsewhere => return None,
        Beside::Before => return Some((State::Waiting, format!("still wants {}", short(theirs)))),
        Beside::Same => String::new(),
        Beside::After => format!(" a later commit, {}", short(theirs)),
        Beside::Alike => format!(" an earlier commit that gives the same, {}", short(theirs)),
    };
    let why = wants.why.as_deref().unwrap_or("it said nothing");
    if let (true, Some(unverified)) = (wants.in_place, &wants.unverified) {
        let which = if which.is_empty() { " it" } else { &which };
        return Some((State::Held, format!("runs{which}, not verified: {unverified}")));
    }
    Some(match (wants.in_place, wants.outcome.as_deref()) {
        (true, _) if which.is_empty() => (State::Done, "runs it".to_owned()),
        (true, _) => (State::Done, format!("runs{which}")),
        (false, Some("held")) => (State::Held, format!("holds{which} for approval: {why}")),
        (false, Some("failed")) => (State::Held, format!("failed to put{which} in place: {why}")),
        (false, Some(_)) => (State::Waiting, format!("wants{which} and waits: {why}")),
        (false, None) => (State::Waiting, format!("wants{which} and has not tried it")),
    })
}

/// A take's standing with a commit beside the change's, by the name of how it `ended`.
fn standing(beside: Beside, theirs: &str, ended: &str, said: &str) -> Option<(State, String)> {
    if matches!(beside, Beside::Same | Beside::After) && provable_steps::take::tried_again(ended) {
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
        (Beside::Alike, true) => Some((
            State::Done,
            format!("stands on an earlier commit that gives the same, {}", short(theirs)),
        )),
        (Beside::Before | Beside::Alike, _) => Some((State::Waiting, format!("still at {}", short(theirs)))),
        (Beside::Elsewhere, _) => None,
    }
}

/// What things that stand so come to together.
fn of(states: &[State]) -> State {
    [State::Held, State::Waiting, State::Unread, State::Done]
        .into_iter()
        .find(|state| states.contains(state))
        .unwrap_or(State::NotSeen)
}

fn counted(states: &[State], what: &str) -> String {
    let mut said = vec![];
    for state in [State::Done, State::Waiting, State::Held, State::Unread, State::NotSeen] {
        let count = states.iter().filter(|stands| **stands == state).count();
        if count > 0 {
            said.push(format!("{count} {}", state.word()));
        }
    }
    format!("{what}: {}", said.join(", "))
}

fn states(parts: &[Part]) -> Vec<State> {
    parts.iter().map(|part| part.state).collect()
}

/// `first`, and what else there is to say of it.
fn joined(first: String, more: Option<String>) -> String {
    match more {
        Some(more) => format!("{first}; {more}"),
        None => first,
    }
}

/// Where the change `asked` names stands.
pub fn change(asked: &Asked) -> Change {
    let subject = git(asked.repository, &["log", "-1", "--format=%s", asked.commit])
        .ok()
        .map(|subject| subject.trim().to_owned())
        .filter(|subject| !subject.is_empty());
    let admissions = admissions::of(asked.state, asked.target, asked.commit);
    let admissions: Vec<Admission> = admissions.into_iter().map(|(_, admission)| admission).collect();
    let read = furthest(asked.repository, asked.target, asked.channels);
    let moves = moves(asked.repository, asked.target, &read);
    let look = Look::new(asked, &moves);
    let (proved, admitted) = (look.proved(&admissions), look.admitted(admissions.last()));
    let published = look.published(read == provable_observation::channel::reference(asked.target));
    let stages = vec![proved, admitted, published, look.taken(), look.deployed()];
    Change {
        schema: SCHEMA,
        target: asked.target.to_owned(),
        commit: asked.commit.to_owned(),
        subject,
        stands: of(&stages.iter().map(|stage| stage.state).collect::<Vec<_>>()),
        stages,
    }
}

/// One look at a change: what is asked, and what the target's channel has named.
struct Look<'a> {
    asked: &'a Asked<'a>,
    commit: &'a str,
    /// The channel's moves, newest first, or why none could be read.
    moves: &'a Result<Vec<Move>, String>,
    /// The commits the channel has named, newest first. One passed over has its place among
    /// them all the same: whoever runs a commit named after it has what it brings.
    order: Vec<&'a str>,
    /// Whether the channel has named this commit, or has gone past it without.
    named: bool,
    passed_over: bool,
}

impl<'a> Look<'a> {
    fn new(asked: &'a Asked<'a>, moves: &'a Result<Vec<Move>, String>) -> Look<'a> {
        let mut look = Look {
            asked,
            commit: asked.commit,
            moves,
            order: moves
                .iter()
                .flatten()
                .map(|(_, _, admitted)| admitted.as_str())
                .collect(),
            named: false,
            passed_over: false,
        };
        look.named = look.order.contains(&look.commit);
        if !look.named {
            let after = |names: &&&str| look.before(look.commit, names) == Some(true);
            let place = look.order.iter().take_while(after).count();
            look.passed_over = place > 0;
            if look.passed_over {
                look.order.insert(place, look.commit);
            }
        }
        look
    }

    /// Whether Git says `one` is `other` or comes before it; none when it has not both, which
    /// is no answer.
    fn before(&self, one: &str, other: &str) -> Option<bool> {
        provable_supervise::git::comes_after(self.asked.repository, one, other)
    }

    /// Whether `commit` is this one, or another of this repository's that the channel named.
    fn ours(&self, commit: &str) -> bool {
        commit == self.commit || self.order.contains(&commit)
    }

    /// Where `theirs` is beside this commit, by what the channel's records say each gives.
    fn beside(&self, theirs: &str) -> Beside {
        match beside(&self.order, self.commit, theirs) {
            Beside::Before if self.gives_the_same(theirs) => Beside::Alike,
            beside => beside,
        }
    }

    /// Whether `theirs`, which the channel named earlier, gives the same as this commit, or, for
    /// one passed over, as the move that brought it.
    fn gives_the_same(&self, theirs: &str) -> bool {
        let moves = || self.moves.iter().flatten();
        let to = |commit: &str| Some(&moves().find(|(_, _, admitted)| admitted == commit)?.0);
        let up_to_this = self.order.iter().position(|named| *named == self.commit);
        let brought = up_to_this.and_then(|at| self.order[..=at].iter().rev().find_map(|named| to(named)));
        matches!((brought, to(theirs)), (Some(this), Some(that)) if give_the_same(self.asked.repository, that, this))
    }

    /// The commit of ours that another repository's lock means by `locked`: itself, or the
    /// one the move of our channel at `locked` names.
    fn locked(&self, locked: &str) -> Option<String> {
        if self.ours(locked) {
            return Some(locked.to_owned());
        }
        let mut moves = self.moves.iter().flatten();
        let named = moves.find(|(channel, _, _)| channel == locked);
        named.map(|(_, _, admitted)| admitted.clone())
    }

    /// This commit, or the later one of ours, that the lock on `branch` of the repository in
    /// `folder` has, as its remotes had the branch when they were last fetched. A commit of
    /// its own may bring it as well as a take does, and leaves no take's record.
    fn on_branch(&self, folder: &Path, branch: &str) -> Option<String> {
        let named = format!("refs/remotes/*/{branch}");
        let refs = git(folder, &["for-each-ref", "--format=%(refname)", &named]).ok()?;
        refs.lines()
            .filter_map(|at| crate::brought::locks(folder, at, &|locked| self.locked(locked)))
            .find(|theirs| !matches!(self.beside(theirs), Beside::Before | Beside::Elsewhere))
    }

    /// The other repositories that have run on this machine.
    fn others(&self) -> Vec<PathBuf> {
        let this = self.asked.repository.canonicalize().ok();
        let registered = self.asked.cache.map(crate::status::registered).unwrap_or_default();
        registered
            .into_iter()
            .filter(|folder| folder.canonicalize().ok() != this)
            .collect()
    }

    /// Proved: each system's checks, as the newest admission found them, with what any gate
    /// of this commit waited for from that system.
    fn proved(&self, admissions: &[Admission]) -> Stage {
        let stage = |state: State, said: &str| Stage::whole("proved", state, said.to_owned());
        let Some(newest) = admissions.last() else {
            return stage(
                State::NotSeen,
                match self.named {
                    true => "the gate that admitted it is elsewhere, and its record with it",
                    false => "no gate here has judged this commit",
                },
            );
        };
        let mut systems: BTreeMap<&str, (usize, usize, usize, Option<String>)> = BTreeMap::new();
        for requirement in newest
            .requirements
            .iter()
            .filter(|requirement| requirement.kind == "check")
        {
            let (met, all, taken, why) = systems.entry(&requirement.system).or_default();
            *all += 1;
            *met += usize::from(requirement.met);
            *taken += usize::from(requirement.signed_by.is_some());
            if !requirement.met && why.is_none() {
                let said = requirement.why.as_deref().unwrap_or("it does not say why");
                *why = Some(format!("{}: {said}", requirement.name));
            }
        }
        if systems.is_empty() {
            return stage(State::NotSeen, "the target requires no check");
        }
        let parts: Vec<Part> = systems
            .into_iter()
            .map(|(system, (met, all, taken, why))| {
                let mut said = format!("{met} of {all} checks");
                if taken > 0 {
                    said.push_str(&format!(", {taken} taken signed from another machine"));
                }
                if let Some(waited) = waited(admissions, system) {
                    said.push_str(&format!(", {waited}"));
                }
                Part {
                    who: system.to_owned(),
                    state: if met == all { State::Done } else { State::Waiting },
                    said: joined(said, why),
                    ..Default::default()
                }
            })
            .collect();
        Stage::of("proved", &states(&parts), "systems", parts)
    }

    /// Admitted: the newest gate's answer, and what the commit's claims came to.
    fn admitted(&self, newest: Option<&Admission>) -> Stage {
        let (state, said) = match newest {
            // The channel names only what a gate admitted.
            None if self.named => (
                State::Done,
                "by a gate elsewhere, since the channel names it".to_owned(),
            ),
            None if self.passed_over => (State::NotSeen, "not judged here, and the channel is past it".to_owned()),
            None => (
                State::Waiting,
                format!(
                    "not judged here yet: `provable admit {}` judges it and says what it waits on",
                    self.asked.target
                ),
            ),
            Some(admission) => {
                let at = &admission.at;
                match admission.admitted {
                    true => (State::Done, joined(format!("at {at}"), self.claims())),
                    false => (
                        State::Held,
                        format!("the newest gate, at {at}, did not admit it: {}", unmet(admission)),
                    ),
                }
            }
        };
        Stage::whole("admitted", state, said)
    }

    fn claims(&self) -> Option<String> {
        let judgement = crate::claims::newest(self.asked.state, self.commit)?;
        let claims = judgement.judged.iter();
        let said: Vec<String> = claims
            .map(|claim| format!("{} {}", claim.kind, claim.bearing.words()))
            .collect();
        (!said.is_empty()).then(|| format!("claims: {}", said.join(", ")))
    }

    /// Published: the move of the target's channel that names it. `own` when the channel read
    /// is the checkout's, and not a remote's.
    fn published(&self, own: bool) -> Stage {
        let asked = self.asked;
        let (mut state, mut said) = match self.moves {
            Err(_) => (
                State::NotSeen,
                format!("this repository has no channel for {}", asked.target),
            ),
            Ok(moves) => self.named_in(moves),
        };
        // A move made in this checkout and pushed nowhere is no word to anyone who follows.
        let without = match own && self.moves.is_ok() {
            true => only_here(asked.repository, asked.target, asked.channels),
            false => vec![],
        };
        if !without.is_empty() {
            said.push_str(&format!(
                "; that is this checkout's own channel, and {} has not its last move",
                without.join(" and ")
            ));
        }
        // Until every remote has said what its channel is, one not seen to name it may.
        if state != State::Done {
            for published in asked.channels {
                if let Err(why) = &published.channels {
                    state = State::Unread;
                    said.push_str(&format!("; {} may name it, but {why}", published.remote));
                }
            }
        }
        Stage::whole("published", state, said)
    }

    /// What the channel's moves say of this commit.
    fn named_in(&self, moves: &[Move]) -> (State, String) {
        if let Some((channel, at, _)) = moves.iter().find(|(_, _, admitted)| admitted == self.commit) {
            let holds = crate::holds::newest(self.asked.state, self.asked.target, self.commit);
            let named = format!("the channel named it at {at} ({})", short(channel));
            return (State::Done, joined(named, holds.map(|holds| holds.said())));
        }
        let Some((_, _, names)) = moves.first() else {
            return (State::Waiting, "the channel has named nothing".into());
        };
        let at = short(names);
        if self.passed_over {
            let said = format!("the channel names a later commit, {at}, and passed over this one");
            return (State::Done, said);
        }
        // A channel only moves forward, so it will not come to a commit it is not before.
        match self.before(names, self.commit) == Some(false) {
            true => (
                State::Held,
                format!(
                    "the channel names {at}, which this commit is not after, and a channel only moves forward: the \
                     branch was rewritten since, or this commit is on another"
                ),
            ),
            false => (State::Waiting, format!("the channel names {at}, and not this commit")),
        }
    }

    /// Taken: each repository that takes this one's commits, by its records on this machine,
    /// by its own word, and by what the other machines asked say they have.
    fn taken(&self) -> Stage {
        let asked = self.asked;
        let mut taken = self.taken_here();
        // Those named when asked, then those the machine's file names and the asking did not.
        let declared = asked.declared.iter().map(|taker| &taker.repository);
        let declared = declared.filter(|address| !asked.takers.contains(address));
        taken.extend(asked.takers.iter().chain(declared).map(|address| self.told(address)));
        taken.extend(self.taken_elsewhere());
        let once = by_repository(&taken);
        match once.is_empty() {
            true => Stage {
                parts: taken,
                ..Stage::whole(
                    "taken",
                    State::NotSeen,
                    "no repository seen here takes this one's commits".into(),
                )
            },
            false => Stage::of("taken", &once, "repositories", taken),
        }
    }

    /// The takes of the repositories that have run on this machine, by their records.
    fn taken_here(&self) -> Vec<Part> {
        let mut taken = vec![];
        for folder in self.others() {
            let state = folder.join(".provable");
            for input in provable_steps::take::inputs(&state) {
                taken.extend(self.take_of(&folder, &state, &input));
            }
        }
        taken
    }

    /// The take of `input` by the repository in `folder` that says most of this commit: the
    /// newest of this one, else of another the channel named.
    fn take_of(&self, folder: &Path, state: &Path, input: &str) -> Option<Part> {
        let records = provable_steps::take::takes(state, input);
        let newest = |of: &dyn Fn(&str) -> bool| records.iter().rev().find(|record| of(&record.began.work.commit));
        let record = newest(&|taken| taken == self.commit).or_else(|| newest(&|taken| self.ours(taken)))?;
        let (taken, ended) = (&record.began.work.commit, record.ended.found.came.name());
        let (mut stands, mut said) = standing(self.beside(taken), taken, &ended, &record.ended.said)?;
        let mut at = record.began.began.clone();
        if stands != State::Done
            && let Some(theirs) = self.on_branch(folder, &record.began.work.branch)
        {
            (stands, said) = (State::Done, format!("a commit of its own brought {}", short(&theirs)));
        }
        // One going on is newer than any that ended.
        let trying = provable_steps::take::open(state, input).filter(|open| self.ours(&open.work.commit));
        if let Some(trying) = trying.filter(|_| stands != State::Done) {
            (stands, at) = (State::Waiting, trying.began);
            said.push_str(&format!(", and trying {}", short(&trying.work.commit)));
        }
        let whole = provable_steps::take::recorded_as(state, input, &record.began.name);
        let name = folder.file_name().map(|name| name.to_string_lossy().into_owned());
        Some(Part {
            who: name.unwrap_or_else(|| folder.display().to_string()),
            state: stands,
            at: Some(at),
            said,
            record: Some(whole.display().to_string()),
            ..Default::default()
        })
    }

    /// What the repository at `address` says of its own takes where its channel is published,
    /// fetched and read as its word. This is seen from any machine that can read the
    /// repository, where a take's record is seen only where the take ran.
    fn told(&self, address: &str) -> Part {
        let repository = self.asked.repository;
        let name = address.trim_end_matches('/').rsplit('/').next().unwrap_or(address);
        let name = name.trim_end_matches(".git");
        let refs = match provable_observation::taken::of(repository, address) {
            Ok(refs) => refs,
            Err(why) => {
                return Part {
                    who: name.to_owned(),
                    state: State::Unread,
                    said: why,
                    ..Default::default()
                };
            }
        };
        let words: Vec<(String, provable_observation::taken::Took)> = refs
            .iter()
            .flat_map(|(_, reference)| provable_observation::taken::commits(repository, reference))
            .collect();
        let heard = self.heard_by(address, &words);
        let who = format!("{name}, as it says, {}", heard.how);
        // The newest word of this commit, else of another of this repository's, that is
        // signed as asked.
        let of_it = words.iter().filter(|(_, took)| took.commit == self.commit);
        let of_ours = words
            .iter()
            .filter(|(_, took)| took.commit != self.commit && self.ours(&took.commit));
        let mut unsigned = 0;
        let newest = of_it.chain(of_ours).find(|(at, _)| {
            let keys = &heard.keys;
            let signed =
                keys.is_empty() || provable_observation::signed::signed_by(repository, at, keys).unwrap_or(false);
            unsigned += usize::from(!signed);
            signed
        });
        let stands = newest.and_then(|(_, took)| {
            let mut said = took.ended.replace('_', " ");
            if !took.failed.is_empty() {
                said.push_str(&format!(": {}", took.failed.join(", ")));
            }
            let differed: Vec<Differed> = took.differed.iter().map(Differed::from).collect();
            let said = joined(said, differed_said(&differed, None));
            let stands = standing(self.beside(&took.commit), &took.commit, &took.ended, &said)?;
            Some((took, stands))
        });
        if let Some((took, (state, said))) = stands {
            return Part {
                who,
                state,
                at: Some(took.at.clone()),
                said,
                record: Some(format!(
                    "{} of {address}",
                    provable_observation::taken::reference(&took.input)
                )),
                ..Default::default()
            };
        }
        let said = match (unsigned, &heard.remembered) {
            (0, _) => "it says nothing of a take of this repository's commits".into(),
            (unsigned, Some(remembered)) => format!(
                "nothing it says of a take of this repository's commits is signed by the key first seen for it; \
                 {unsigned} unsigned or signed by another were not read (to take another key as its own, remove {})",
                remembered.display()
            ),
            (unsigned, None) => format!(
                "nothing it says of a take of this repository's commits is signed by a key given; {unsigned} \
                 unsigned or signed by another were not read"
            ),
        };
        Part {
            who,
            state: State::NotSeen,
            said,
            ..Default::default()
        }
    }

    /// Whose signature is asked for on the `words` of the repository at `address`. The keys
    /// given, when any are. Else the keys this machine's file names for the repository, when
    /// it names any: that is said by whoever keeps the machine, and a key first seen is only
    /// what was there. Else the key this state folder remembers for the repository: the one
    /// that signed what it said the first time it was read. Else, this being that first time,
    /// the key that signed its newest word, which is remembered from now on. Whoever can push
    /// to a repository can write its taken ref; only who holds the key can sign what is on
    /// it, and after the first reading only that key's word is taken.
    fn heard_by(&self, address: &str, words: &[(String, provable_observation::taken::Took)]) -> Heard {
        let asked = self.asked;
        let by = |keys: Vec<String>, how: &'static str| Heard {
            keys,
            how,
            remembered: None,
        };
        if !asked.signed_by.is_empty() {
            return by(asked.signed_by.to_vec(), "signed");
        }
        let declared = asked.declared.iter().find(|taker| taker.repository == address);
        if let Some(taker) = declared.filter(|taker| !taker.signed_by.is_empty()) {
            return by(taker.signed_by.clone(), "signed by a key this machine names for it");
        }
        let Ok(pin) = Name::new(format!("takers/{}.json", provable_records::digest(address))) else {
            return by(vec![], "unchecked");
        };
        let store = DirectoryStore::new(asked.state);
        if let Ok(Some(remembered)) = provable_records::read::<TakerKey>(&store, &pin) {
            return Heard {
                remembered: Some(asked.state.join(pin.as_str())),
                ..by(vec![remembered.key], "signed by the key first seen")
            };
        }
        let first = words.iter().find_map(|(at, _)| {
            let key = provable_observation::signed::signer_of(asked.repository, at)?;
            let signed = provable_observation::signed::signed_by(asked.repository, at, std::slice::from_ref(&key));
            signed.unwrap_or(false).then_some(key)
        });
        let Some(key) = first else {
            return by(vec![], "unchecked");
        };
        let taker = TakerKey {
            address: address.to_owned(),
            key: key.clone(),
            at: provable_steps::timestamp(std::time::SystemTime::now()),
        };
        let _ = provable_records::create(&store, &pin, &taker);
        by(vec![key], "signed by a key first seen now")
    }

    /// The takes that each other machine asked says its repositories made.
    fn taken_elsewhere(&self) -> Vec<Part> {
        let mut taken = vec![];
        for (machine, status) in self.answered() {
            for repository in status["repositories"].as_array().into_iter().flatten() {
                let folder = repository["folder"].as_str().unwrap_or("a repository");
                for take in repository["takes"].as_array().into_iter().flatten() {
                    let (Some(theirs), Some(ended)) = (take["commit"].as_str(), take["ended"].as_str()) else {
                        continue;
                    };
                    let said = take["said"].as_str().unwrap_or_default();
                    let stands = standing(self.beside(theirs), theirs, ended, said);
                    taken.extend(stands.map(|(state, said)| Part {
                        who: format!("{machine}: {}", folder.rsplit('/').next().unwrap_or(folder)),
                        state,
                        at: take["at"].as_str().map(str::to_owned),
                        said,
                        record: Some(format!("the takes of {folder}, on {machine}")),
                        ..Default::default()
                    }));
                }
            }
        }
        taken
    }

    /// Each other machine that gave its status, with it.
    fn answered(&self) -> impl Iterator<Item = (&'a str, &'a serde_json::Value)> {
        let machines = self.asked.machines.iter();
        machines.filter_map(|(machine, said)| Some((machine.as_str(), said.as_ref().ok()?)))
    }

    /// What this machine's deployments want, and what each machine asked says its own do.
    fn wanted(&self) -> Vec<Wants> {
        let here = |root| crate::status::deployments(root, provable_observe::now_ms());
        let deployments = self.asked.deploy.map(here).unwrap_or_default();
        let mut wants: Vec<Wants> = deployments
            .into_iter()
            .map(|deployment| Wants {
                machine: "this machine".into(),
                name: deployment.name,
                target: deployment.target,
                commit: deployment.commit,
                in_place: deployment.in_place,
                unverified: deployment.unverified,
                at: deployment.wanted,
                outcome: deployment.waiting.outcome,
                why: deployment.overdue.or(deployment.waiting.why),
            })
            .collect();
        for (machine, status) in self.answered() {
            for deployment in status["machine"]["deploying"].as_array().into_iter().flatten() {
                let text = |value: &serde_json::Value| value.as_str().map(str::to_owned);
                wants.extend(text(&deployment["commit"]).map(|commit| Wants {
                    machine: machine.to_owned(),
                    name: text(&deployment["name"]).unwrap_or_else(|| "a deployment".into()),
                    target: text(&deployment["target"]).unwrap_or_else(|| self.asked.target.to_owned()),
                    commit,
                    in_place: deployment["in_place"] == true,
                    unverified: text(&deployment["unverified"]),
                    at: text(&deployment["wanted"]),
                    outcome: text(&deployment["waiting"]["outcome"]),
                    why: text(&deployment["overdue"]).or(text(&deployment["waiting"]["why"])),
                }));
            }
        }
        wants
    }

    /// What each commit that `wants` name of another repository brings of this one's: those
    /// the channel did not name, unless this repository has them.
    fn brought(&self, wants: &[Wants]) -> BTreeMap<String, Brought> {
        let foreign: BTreeSet<String> = wants
            .iter()
            .filter(|wants| beside(&self.order, self.commit, &wants.commit) == Beside::Elsewhere)
            .map(|wants| wants.commit.clone())
            .filter(|theirs| !provable_supervise::git::has(self.asked.repository, theirs))
            .collect();
        if foreign.is_empty() {
            return BTreeMap::new();
        }
        let ours = |locked: &str| self.locked(locked);
        crate::brought::brought(&self.others(), &foreign, &ours, self.asked.fetched)
    }

    /// Deployed: what each deployment here, and on each machine asked, runs of this change. A
    /// deployment is of this repository when the commit it wants is one of this repository's,
    /// whichever of its targets it asks: a configuration's target is admitted at the commit
    /// the branch's own target admitted. One that wants another repository's commit is of
    /// this one too when that commit's lock brings one of ours.
    fn deployed(&self) -> Stage {
        let wants = self.wanted();
        let brought = self.brought(&wants);
        let silent = self.asked.machines.iter().filter_map(|(machine, said)| {
            Some(Part {
                who: machine.clone(),
                state: State::Unread,
                said: format!("it gave no status: {}", said.as_ref().err()?),
                ..Default::default()
            })
        });
        let mut running: Vec<Part> = silent.collect();
        // What is said once of several: the deployments of one machine that stand alike by one
        // commit of another repository, or whose commit could not be told.
        let mut alike: Vec<(Part, &str, Vec<String>)> = vec![];
        let mut unknown: BTreeMap<&str, (Vec<&str>, Option<&str>)> = BTreeMap::new();
        for wants in &wants {
            let stands = |theirs: &str| deployed(self.beside(theirs), theirs, wants);
            let other = wants.target != self.asked.target;
            let named = match other {
                false => wants.name.clone(),
                true => format!("{} (target {})", wants.name, wants.target),
            };
            if let Some((state, said)) = stands(&wants.commit) {
                running.push(Part {
                    follows: other.then(|| Follows::Target(wants.target.clone())),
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
                        state,
                        said: format!("{said}, by {by} at {}", short(&wants.commit)),
                        ..Default::default()
                    };
                    let same = alike
                        .iter_mut()
                        .find(|(one, machine, _)| *one == part && *machine == wants.machine);
                    match same {
                        Some((_, _, names)) => names.push(named),
                        None => alike.push((part, &wants.machine, vec![named])),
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
        for (machine, _) in self.answered() {
            let of_it = format!("{machine}: ");
            if !unknown.contains_key(machine) && !running.iter().any(|part| part.who.starts_with(&of_it)) {
                running.push(Part {
                    who: machine.to_owned(),
                    said: "no deployment there is known to want a commit of this repository".into(),
                    ..Default::default()
                });
            }
        }
        running.extend(unknown.into_iter().map(|(machine, (names, unread))| {
            let names = names.join(", ");
            let (state, said) = match unread {
                Some(why) => (State::Unread, format!("what brings {names} is not known: {why}")),
                None => (
                    State::NotSeen,
                    format!("no repository here has the commit wanted by {names}"),
                ),
            };
            Part {
                who: machine.to_owned(),
                state,
                said,
                ..Default::default()
            }
        }));
        match running.is_empty() {
            true => Stage::whole(
                "deployed",
                State::NotSeen,
                "no deployment seen here wants this repository's commits; another machine is asked with --machine"
                    .into(),
            ),
            false => Stage::of("deployed", &states(&running), "deployments", running),
        }
    }
}

/// By whose signature what a repository says is read: `keys`, or with none, unchecked.
struct Heard {
    keys: Vec<String>,
    how: &'static str,
    /// Where the key is remembered, when it is the one first seen.
    remembered: Option<PathBuf>,
}

impl Stage {
    /// A stage that is said as one thing, of no parts.
    fn whole(stage: &'static str, state: State, said: String) -> Stage {
        Stage {
            stage,
            state,
            said,
            parts: vec![],
        }
    }

    /// A stage that stands as `states`, each of one of `what`, do together.
    fn of(stage: &'static str, states: &[State], what: &str, parts: Vec<Part>) -> Stage {
        Stage {
            stage,
            state: of(states),
            said: counted(states, what),
            parts,
        }
    }
}

/// What the last gate of a commit that waited for `system`'s part says of the wait.
fn waited(admissions: &[Admission], system: &str) -> Option<String> {
    let mut waits = admissions.iter().flat_map(|admission| &admission.waited);
    let wait = waits.rfind(|wait| wait.system == system)?;
    let (seconds, what) = (wait.seconds, &wait.what);
    Some(match (wait.met, &wait.said) {
        (true, _) => format!("after waiting {seconds}s for its {what}"),
        (false, Some(said)) => format!("waited {seconds}s for its {what}, and it said: {said}"),
        (false, None) => format!("waited {seconds}s for its {what}, which did not come"),
    })
}

/// How many of an admission's requirements are unmet, and the first of them.
fn unmet(admission: &Admission) -> String {
    let requirements = admission.requirements.iter();
    let unmet: Vec<String> = requirements
        .filter(|requirement| !requirement.met)
        .map(|requirement| format!("{} {}", requirement.kind, requirement.name))
        .collect();
    format!(
        "{} unmet ({}{})",
        unmet.len(),
        unmet[..unmet.len().min(3)].join(", "),
        if unmet.len() > 3 { ", …" } else { "" }
    )
}

/// How each repository in `taken` stands. One may be heard twice, by its take's record here
/// and by its own word: it is one repository, standing as the worse of the two says, and as
/// either says when the other has not seen or could not be asked.
fn by_repository(taken: &[Part]) -> Vec<State> {
    let rank = |state: State| match state {
        State::Held => 4,
        State::Waiting => 3,
        State::Done => 2,
        State::Unread => 1,
        State::NotSeen => 0,
    };
    let mut each: BTreeMap<&str, State> = BTreeMap::new();
    for part in taken {
        let name = part.who.split(", as it says").next().unwrap_or(&part.who);
        let stands = each.entry(name).or_insert(part.state);
        if rank(part.state) > rank(*stands) {
            *stands = part.state;
        }
    }
    each.into_values().collect()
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
