//! What stands between here and converged (`provable converge`; docs/design.md, Converging):
//! that every repository which takes a channel has taken its newest admitted commit, and that
//! every deployment runs it.
//!
//! It is the newest commit of each channel of each repository that has run on this machine,
//! read as `provable show change` reads one, with only what is not done kept and put in the
//! order the repositories take each other. Nothing is run, and nothing is judged again.

use crate::brought::Fetched;
use crate::change::{Asked, Follows, Part, State, change, named, published};
use crate::git::{git, short};
use crate::machine::{Machine, plain};
use serde::Serialize;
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
}

/// The targets of `repository` that have a channel, by its own refs and its remotes'.
fn targets(repository: &Path, remotes: &[crate::change::Published]) -> BTreeSet<String> {
    let under = crate::channel::reference("");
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
    let fetched = Fetched::default();
    let folders = crate::status::registered(around.cache);
    let names = names(&folders);
    let named_as = |name: &str| names.get(name).cloned().unwrap_or_else(|| name.to_owned());
    let mut unread: Vec<Unread> = vec![];
    for (host, status) in around.machines {
        if let Err(why) = status {
            unread.push(Unread {
                who: host.clone(),
                said: format!("it gave no status, so what it takes and runs is not known: {why}"),
            });
        }
    }
    let nobody = Machine::default();
    let machine = around.machine.as_ref().unwrap_or_else(|why| {
        unread.push(Unread {
            who: "this machine's file".into(),
            said: format!("who else takes what is not known: {why}"),
        });
        &nobody
    });

    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    // Each repository followed, with one that takes it.
    let mut takes: BTreeSet<(String, String)> = BTreeSet::new();
    let (mut channels, mut between) = (vec![], vec![]);
    // What follows another channel than the one it is behind.
    let mut elsewhere: Vec<(Follows, Between)> = vec![];
    for folder in &folders {
        let repository = named_as(&last(&folder.display().to_string()));
        let remotes = published(folder);
        for (remote, why) in remotes
            .iter()
            .filter_map(|remote| Some((&remote.remote, remote.channels.as_ref().err()?)))
        {
            unread.push(Unread {
                who: format!("{remote} of {}", folder.display()),
                said: format!("it may have admitted a later commit: {why}"),
            });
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
                repository: repository.clone(),
                target,
                commit,
                subject: found.subject.clone(),
            };
            let parts = |name: &str| {
                let stage = found.stages.iter().find(|stage| stage.stage == name);
                stage.map(|stage| stage.parts.clone()).unwrap_or_default()
            };
            // A repository is heard by its records here, by its own word, and by another
            // machine's, which names it behind that machine.
            let mut taken: BTreeMap<String, Part> = BTreeMap::new();
            for part in parts("taken") {
                let who = part.who.split(", as it says").next().unwrap_or_default();
                let who = named_as(who.rsplit(": ").next().unwrap_or(who));
                if taken.get(&who).is_none_or(|other| says_more(&part, other)) {
                    taken.insert(who, part);
                }
            }
            takes.extend(taken.keys().map(|who| (repository.clone(), who.clone())));
            let taken = taken.into_iter().map(|(who, part)| ("taken", who, part));
            // What gave no answer is said once, and not for each channel.
            let deployed = parts("deployed").into_iter();
            let deployed = deployed.filter(|part| !unread.iter().any(|one| one.who == part.who));
            let deployed = deployed.map(|part| ("deployed", part.who.clone(), part));
            for (stage, who, part) in taken.chain(deployed) {
                let by = match &part.follows {
                    Some(Follows::Repository(by)) => Some(named_as(by)),
                    _ => None,
                };
                takes.extend(by.iter().map(|by| (repository.clone(), by.clone())));
                if matches!(part.state, State::Done | State::NotSeen) {
                    continue;
                }
                let one = Between {
                    newest: newest.clone(),
                    stage,
                    state: part.state,
                    at: part.at,
                    said: part.said,
                    record: part.record,
                    act: act(stage, part.state, &who, &repository, by.as_deref()),
                    who,
                };
                match (part.follows, by) {
                    (_, Some(by)) => elsewhere.push((Follows::Repository(by), one)),
                    (Some(follows), _) => elsewhere.push((follows, one)),
                    (None, _) => between.push(one),
                }
            }
            channels.push(newest);
        }
    }
    // A deployment that follows another target's channel is said under that one, where there
    // is one. One that is behind by another repository's commit is left out only where another
    // line says why: that the repository has not taken this, or that the same machine is behind
    // that repository's own channel.
    let host = |who: &str| who.split(": ").next().unwrap_or_default().to_owned();
    let said_elsewhere = |follows: &Follows, one: &Between| match follows {
        Follows::Target(target) => channels
            .iter()
            .any(|newest: &Newest| newest.repository == one.newest.repository && newest.target == *target),
        Follows::Repository(by) => between.iter().any(|other: &Between| match other.stage {
            "taken" => other.newest == one.newest && other.who == *by,
            _ => other.newest.repository == *by && host(&other.who) == host(&one.who),
        }),
    };
    let rest: Vec<Between> = elsewhere
        .into_iter()
        .filter(|(follows, one)| !said_elsewhere(follows, one))
        .map(|(_, one)| one)
        .collect();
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
pub fn wait(options: &Options, news: &mut dyn FnMut(&str)) -> Converged {
    let began = Instant::now();
    let machine = crate::machine::here();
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
