//! What stands between here and converged (`provable converge`; docs/design.md, Converging):
//! that every repository which takes a channel has taken its newest admitted commit, and that
//! every deployment runs it.
//!
//! It is the newest commit of each channel of each repository that has run on this machine,
//! read as `provable show change` reads one, with only what is not done kept and put in the
//! order the repositories take each other. Nothing is run, and nothing is judged again.

use crate::brought::{Fetched, have};
use crate::change::{Asked, Change, Follows, Part, State, change, named, published};
use crate::machine::{Machine, plain};
use crate::nix::{Nix, at_commit};
use provable_judgement::declared::Differs;
use provable_steps::short;
use provable_supervise::git::git;
use serde::Serialize;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const SCHEMA: &str = "provable.converge.v1";

/// Where this machine keeps what is read, and what the others said.
pub struct Around<'a> {
    pub cache: &'a Path,
    pub deploy: Option<&'a Path>,
    /// Each other machine asked, with its status document or why it gave none.
    pub machines: &'a [(String, Result<serde_json::Value, String>)],
    /// The machine's file, which names who else takes what, or why it could not be read.
    pub machine: &'a Result<Machine, String>,
    pub flakes: &'a Flakes<'a>,
}

/// What the flakes at admitted commits declare. A commit's never changes, so each is
/// evaluated once however often this looks.
pub struct Flakes<'a> {
    nix: &'a dyn Nix,
    read: RefCell<BTreeMap<String, BTreeMap<String, Differs>>>,
}

impl<'a> Flakes<'a> {
    pub fn of(nix: &'a dyn Nix) -> Flakes<'a> {
        Flakes {
            nix,
            read: RefCell::default(),
        }
    }

    /// What the flake of the repository in `folder` has at another version than provable
    /// gives, at `commit`. A commit that is gone from the repository and its remotes says
    /// nothing: a target that was given up leaves such a channel behind, and the newest
    /// commit of the one that took its place is asked too.
    fn differs(&self, folder: &Path, commit: &str, fetched: &Fetched) -> Result<BTreeMap<String, Differs>, String> {
        if let Some(read) = self.read.borrow().get(commit) {
            return Ok(read.clone());
        }
        let reference = at_commit(&format!("git+file://{}", folder.display()), commit);
        let read = match have(folder, commit, fetched)? {
            true => self.nix.differs(&reference)?,
            false => BTreeMap::new(),
        };
        self.read.borrow_mut().insert(commit.to_owned(), read.clone());
        Ok(read)
    }
}

/// The newest admitted commit of one channel.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Newest {
    pub repository: String,
    pub target: String,
    pub commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

/// One thing that is not at a channel's newest commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Between {
    /// The channel it is behind.
    #[serde(flatten)]
    pub newest: Newest,
    /// `taken` or `deployed`.
    pub stage: &'static str,
    /// The repository, or the machine and its deployment.
    pub who: String,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub said: String,
    /// For a take: where the whole of what is known of it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    /// Whose it is to act, and how.
    pub act: String,
}

/// What gave no answer, so that something may be behind and nobody here knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Unread {
    pub who: String,
    pub said: String,
}

/// Something a repository has at another version than provable gives every project, and why
/// it says it does. It is meant, so it keeps nothing from being converged.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Differing {
    pub repository: String,
    /// What it is: `rust`.
    pub what: String,
    #[serde(flatten)]
    pub differs: Differs,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Converged {
    pub schema: &'static str,
    /// `held` when anything is, else `waiting` when anything is, else `unread` when something
    /// could not be looked at, else `not_seen` when there is no channel here, else `done`:
    /// converged.
    pub stands: State,
    pub channels: Vec<Newest>,
    /// Those that others wait on first.
    pub between: Vec<Between>,
    pub unread: Vec<Unread>,
    pub differing: BTreeSet<Differing>,
}

/// The targets of `repository` that have a channel, by its own refs and its remotes'.
fn targets(repository: &Path, remotes: &[crate::change::Published]) -> BTreeSet<String> {
    let under = provable_observation::channel::reference("");
    let own = git(repository, &["for-each-ref", "--format=%(refname)", &under]).unwrap_or_default();
    let own = own
        .lines()
        .filter_map(|reference| reference.strip_prefix(&under).map(str::to_owned));
    let theirs = remotes.iter().filter_map(|remote| remote.channels.as_ref().ok());
    own.chain(theirs.flatten().map(|(target, _)| target.clone())).collect()
}

/// `by` is the repository whose commit brings it to a deployment, where that is another.
fn act(stage: &str, state: State, who: &str, repository: &str, by: Option<&str>) -> String {
    match (stage, state) {
        (_, State::Unread) => "make it answer: until then it is not known where it stands".into(),
        ("taken", State::Held) => {
            format!("a commit in {who}, or in {repository} where the change there is at fault")
        }
        ("taken", _) => format!("{who} takes it by itself at its next look"),
        (_, State::Held) => "whoever deploys it: approve what it holds, or mend what failed".into(),
        // It has not taken it, or its own channel does not name yet what it took.
        _ => match by {
            Some(by) => format!("{by} takes it, and its machine then deploys that, each by itself"),
            None => "its machine deploys it by itself at its next look".into(),
        },
    }
}

/// How many repositories each stands behind: none for one that takes nothing here. `takes`
/// holds each pair of one followed and one that takes it.
fn depths(takes: &BTreeSet<(String, String)>) -> BTreeMap<&str, usize> {
    let mut depths: BTreeMap<&str, usize> = BTreeMap::new();
    // As many turns as there are pairs reach the end of any chain, and end a circle.
    for _ in 0..takes.len() {
        for (followed, taker) in takes.iter().filter(|(followed, taker)| followed != taker) {
            let after = depths.get(followed.as_str()).copied().unwrap_or(0) + 1;
            let depth = depths.entry(taker).or_default();
            *depth = (*depth).max(after);
        }
    }
    depths
}

/// The name each repository goes by: the folder of its own checkout. A worktree of it, and the
/// address others know it by, have names of their own, which are read as that one.
fn names(folders: &[PathBuf]) -> BTreeMap<String, String> {
    // In a worktree `.git` is a file.
    let (own, worktrees): (Vec<_>, Vec<_>) = folders.iter().partition(|folder| folder.join(".git").is_dir());
    let origins = own.into_iter().chain(worktrees).map(|folder| {
        let origin = git(folder, &["config", "--get", "remote.origin.url"]).unwrap_or_default();
        (last(&folder.display().to_string()), plain(&origin).to_owned())
    });
    let mut by_origin: BTreeMap<String, String> = BTreeMap::new();
    let mut names = BTreeMap::new();
    for (folder, origin) in origins {
        let name = match origin.is_empty() {
            true => folder.clone(),
            false => by_origin.entry(origin).or_insert_with(|| folder.clone()).clone(),
        };
        names.insert(folder, name);
    }
    for (origin, name) in by_origin {
        names.entry(last(&origin)).or_insert(name);
    }
    names
}

/// What a path or an address ends with.
fn last(address: &str) -> String {
    let end = address.trim_end_matches('/').rsplit(['/', ':']).next();
    end.unwrap_or(address).to_owned()
}

/// Whether `one` says more than `other` of how a repository stands with one commit. It has
/// taken it when anyone saw that it did; else what is newest stands, over what is not known.
fn says_more(one: &Part, other: &Part) -> bool {
    let rank = |part: &Part| {
        let known = matches!(part.state, State::Held | State::Waiting);
        let at = part.at.clone().filter(|_| known);
        (part.state == State::Done, known, at, part.state == State::Unread)
    };
    rank(one) > rank(other)
}

/// Look once.
pub fn converge(around: &Around) -> Converged {
    let mut looking = Looking::default();
    for (host, status) in around.machines {
        if let Err(why) = status {
            looking.unread(
                host.clone(),
                format!("it gave no status, so what it takes and runs is not known: {why}"),
            );
        }
    }
    let nobody = Machine::default();
    let machine = around.machine.as_ref().unwrap_or_else(|why| {
        looking.unread(
            "this machine's file".into(),
            format!("who else takes what is not known: {why}"),
        );
        &nobody
    });
    let folders = crate::status::registered(around.cache);
    looking.names = names(&folders);
    let fetched = Fetched::default();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    for folder in &folders {
        let remotes = published(folder);
        for remote in &remotes {
            if let Err(why) = &remote.channels {
                looking.unread(
                    format!("{} of {}", remote.remote, folder.display()),
                    format!("it may have admitted a later commit: {why}"),
                );
            }
        }
        for target in targets(folder, &remotes) {
            let Some(commit) = named(folder, &target, &remotes).into_iter().next() else {
                continue;
            };
            // Another checkout of a repository has its channels too.
            if !seen.insert((target.clone(), commit.clone())) {
                continue;
            }
            let found = change(&Asked {
                repository: folder,
                state: &folder.join(".provable"),
                target: &target,
                commit: &commit,
                cache: Some(around.cache),
                deploy: around.deploy,
                machines: around.machines,
                takers: &[],
                signed_by: &[],
                declared: &machine.followers(folder),
                channels: &remotes,
                fetched: &fetched,
            });
            let newest = Newest {
                repository: looking.named_as(&last(&folder.display().to_string())),
                target,
                commit,
                subject: found.subject.clone(),
            };
            match around.flakes.differs(folder, &newest.commit, &fetched) {
                Ok(differs) => {
                    let of = differs.into_iter().map(|(what, differs)| Differing {
                        repository: newest.repository.clone(),
                        what,
                        differs,
                    });
                    looking.differing.extend(of);
                }
                Err(why) => looking.unread(
                    newest.repository.clone(),
                    format!("what it has at another version than provable is not known: {why}"),
                ),
            }
            looking.channel(newest, found);
        }
    }
    looking.converged()
}

/// What a look at every channel has found so far.
#[derive(Default)]
struct Looking {
    /// What each checkout's repository is called, by the folder's name.
    names: BTreeMap<String, String>,
    channels: Vec<Newest>,
    between: Vec<Between>,
    /// What follows another channel than the one it is behind.
    elsewhere: Vec<(Follows, Between)>,
    /// Each repository followed, with one that takes it.
    takes: BTreeSet<(String, String)>,
    unread: Vec<Unread>,
    differing: BTreeSet<Differing>,
}

impl Looking {
    fn unread(&mut self, who: String, said: String) {
        self.unread.push(Unread { who, said });
    }

    fn named_as(&self, name: &str) -> String {
        self.names.get(name).cloned().unwrap_or_else(|| name.to_owned())
    }

    /// The channel whose newest commit is `newest`, and what is not at that commit, of what
    /// was `found` of it.
    fn channel(&mut self, newest: Newest, found: Change) {
        let parts = |name: &str| {
            let stage = found.stages.iter().find(|stage| stage.stage == name);
            stage.map(|stage| stage.parts.clone()).unwrap_or_default()
        };
        // A repository is heard by its records here, by its own word, and by another
        // machine's, which names it behind that machine.
        let mut taken: BTreeMap<String, Part> = BTreeMap::new();
        for part in parts("taken") {
            let who = part.who.split(", as it says").next().unwrap_or_default();
            let who = self.named_as(who.rsplit(": ").next().unwrap_or(who));
            if taken.get(&who).is_none_or(|other| says_more(&part, other)) {
                taken.insert(who, part);
            }
        }
        let repository = &newest.repository;
        self.takes
            .extend(taken.keys().map(|who| (repository.clone(), who.clone())));
        for (who, part) in taken {
            self.part(&newest, "taken", who, part);
        }
        for part in parts("deployed") {
            // What gave no answer is said once, and not for each channel.
            if !self.unread.iter().any(|one| one.who == part.who) {
                self.part(&newest, "deployed", part.who.clone(), part);
            }
        }
        self.channels.push(newest);
    }

    /// One that takes or runs the commits of a channel, and may be behind its newest.
    fn part(&mut self, newest: &Newest, stage: &'static str, who: String, part: Part) {
        let by = match &part.follows {
            Some(Follows::Repository(by)) => Some(self.named_as(by)),
            _ => None,
        };
        let repository = &newest.repository;
        self.takes.extend(by.iter().map(|by| (repository.clone(), by.clone())));
        if matches!(part.state, State::Done | State::NotSeen) {
            return;
        }
        let one = Between {
            newest: newest.clone(),
            stage,
            state: part.state,
            at: part.at,
            said: part.said,
            record: part.record,
            act: act(stage, part.state, &who, repository, by.as_deref()),
            who,
        };
        match (part.follows, by) {
            (_, Some(by)) => self.elsewhere.push((Follows::Repository(by), one)),
            (Some(follows), _) => self.elsewhere.push((follows, one)),
            (None, _) => self.between.push(one),
        }
    }

    /// Whether a line under another channel says why `one` is behind. A deployment that
    /// follows another target's channel is said under that one, where there is one. One that
    /// is behind by another repository's commit is left out only where another line says why:
    /// that the repository has not taken this, or that the same machine is behind that
    /// repository's own channel.
    fn said_elsewhere(&self, follows: &Follows, one: &Between) -> bool {
        let host = |who: &str| who.split(": ").next().unwrap_or_default().to_owned();
        match follows {
            Follows::Target(target) => self
                .channels
                .iter()
                .any(|newest| newest.repository == one.newest.repository && newest.target == *target),
            Follows::Repository(by) => self.between.iter().any(|other| match other.stage {
                "taken" => other.newest == one.newest && other.who == *by,
                _ => other.newest.repository == *by && host(&other.who) == host(&one.who),
            }),
        }
    }

    fn converged(mut self) -> Converged {
        let elsewhere = std::mem::take(&mut self.elsewhere).into_iter();
        let rest = elsewhere.filter(|(follows, one)| !self.said_elsewhere(follows, one));
        let rest: Vec<Between> = rest.map(|(_, one)| one).collect();
        let Looking {
            mut channels,
            mut between,
            takes,
            unread,
            differing,
            ..
        } = self;
        between.extend(rest);

        let depths = depths(&takes);
        let depth = |repository: &str| depths.get(repository).copied().unwrap_or(0);
        channels.sort_by_key(|newest| depth(&newest.repository));
        // What is held comes before what moves by itself, among what waits on nothing nearer.
        between.sort_by_key(|one: &Between| (depth(&one.newest.repository), one.state != State::Held));

        let any = |state: State| between.iter().any(|one| one.state == state);
        let stands = match () {
            _ if any(State::Held) => State::Held,
            _ if any(State::Waiting) => State::Waiting,
            _ if any(State::Unread) || !unread.is_empty() => State::Unread,
            _ if channels.is_empty() => State::NotSeen,
            _ => State::Done,
        };
        Converged {
            schema: SCHEMA,
            stands,
            channels,
            between,
            unread,
            differing,
        }
    }
}

/// What was found, for a person: a line for each channel all have come to, and for each thing
/// that is not there, what it is behind, what it says and whose it is to act.
pub fn said(found: &Converged) -> Vec<String> {
    let mut lines = vec![];
    for newest in &found.channels {
        let behind: Vec<&Between> = found.between.iter().filter(|one| one.newest == *newest).collect();
        lines.push(format!(
            "{} {} at {}: {}",
            newest.repository,
            newest.target,
            short(&newest.commit),
            match behind.is_empty() {
                true => "all that follow it are there".to_owned(),
                false => format!("{} not there", behind.len()),
            }
        ));
        for one in behind {
            let at = one.at.as_deref().map(|at| format!(" ({at})")).unwrap_or_default();
            lines.push(format!("  {}  {}: {}{at}", one.state.word(), one.who, one.said));
            lines.push(format!("    to act: {}", one.act));
            if let (State::Held, Some(record)) = (one.state, &one.record) {
                lines.push(format!("    all of it: {record}"));
            }
        }
    }
    for one in &found.unread {
        lines.push(format!("unread  {}: {}", one.who, one.said));
    }
    for one in &found.differing {
        lines.push(format!(
            "differs  {} has {} {}: {}",
            one.repository, one.what, one.differs.version, one.differs.why
        ));
    }
    let count = |state: State| found.between.iter().filter(|one| one.state == state).count();
    let unread = match count(State::Unread) + found.unread.len() {
        0 => String::new(),
        some => format!("; {some} could not be looked at"),
    };
    let last = match found.stands {
        State::Done => format!("converged: {} channels, as far as was asked", found.channels.len()),
        State::Held => format!(
            "held: {} by something that wants a commit or a person, {} on their way",
            count(State::Held),
            count(State::Waiting)
        ),
        State::Waiting => format!("still moving: {} on their way, none held", count(State::Waiting)),
        State::Unread => "not known: nothing seen waits or is held".into(),
        State::NotSeen => "not known: no repository that has run on this machine has a channel".into(),
    };
    lines.push(last + &unread);
    lines
}

/// What `provable converge` is asked.
pub struct Options {
    pub cache: PathBuf,
    pub deploy: Option<PathBuf>,
    /// The other machines whose status is asked for, over ssh.
    pub machines: Vec<String>,
    /// The machines told to look where something is on its way (see `hint`).
    pub hints: Vec<String>,
    /// How long to look again while things move.
    pub wait: Duration,
}

/// Look, tell whoever is to act to look too, and look again every few seconds while what is
/// left moves by itself. `news` is told what changed between looks.
pub fn wait(nix: &dyn Nix, options: &Options, news: &mut dyn FnMut(&str)) -> Converged {
    let began = Instant::now();
    let machine = crate::machine::here();
    let flakes = Flakes::of(nix);
    let mut before: Option<Vec<String>> = None;
    // What was on its way when the machines were last told: what is new is told of again.
    let mut told_of: BTreeSet<(Newest, String)> = BTreeSet::new();
    loop {
        let asked = |host: &String| (host.clone(), crate::reach::status(host));
        let found = converge(&Around {
            cache: &options.cache,
            deploy: options.deploy.as_deref(),
            machines: &options.machines.iter().map(asked).collect::<Vec<_>>(),
            machine: &machine,
            flakes: &flakes,
        });
        let waits = found.between.iter().filter(|one| one.state == State::Waiting);
        let waits: BTreeSet<_> = waits.map(|one| (one.newest.clone(), one.who.clone())).collect();
        let new = !waits.is_subset(&told_of);
        told_of = waits;
        if new {
            for (address, told) in crate::hint::send(&options.hints) {
                match told {
                    Ok(()) => news(&format!("{address}: told to look")),
                    Err(why) => news(&format!(
                        "{address}: could not be told to look, and will by itself: {why}"
                    )),
                }
            }
        }
        if !found.stands.unsettled() || began.elapsed() >= options.wait {
            return found;
        }
        let lines = said(&found);
        for line in &lines {
            if before.as_ref().is_none_or(|before| !before.contains(line)) {
                news(line);
            }
        }
        before = Some(lines);
        std::thread::sleep(Duration::from_secs(5));
    }
}
