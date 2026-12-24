//! What stands between here and converged (`provable converge`; docs/design.md, Converging):
//! that every repository which takes a channel has taken its newest admitted commit, and that
//! every deployment runs it.
//!
//! It is the newest commit of each channel of each repository that has run on this machine,
//! read as `provable show change` reads one, with only what is not done kept and put in the
//! order the repositories take each other. Nothing is run, and nothing is judged again.

use crate::brought::Fetched;
use crate::change::{Asked, Follows, State, change, named, published};
use crate::git::git;
use crate::machine::Machine;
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
    /// The machine's file, which names who else takes what.
    pub machine: &'a Machine,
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
    /// `taken` or `deployed`, or `published` for a remote that did not say what it has.
    pub stage: &'static str,
    /// The repository, or the machine and its deployment, or the channel's repository and its
    /// remote.
    pub who: String,
    pub state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    pub said: String,
    /// Whose it is to act, and how.
    pub act: String,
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

/// Look once.
pub fn converge(around: &Around) -> Converged {
    let fetched = Fetched::default();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut takes: BTreeSet<(String, String)> = BTreeSet::new();
    // Those of them whose take was heard of, from any side.
    let mut heard: BTreeSet<(String, String)> = BTreeSet::new();
    let (mut channels, mut between) = (vec![], vec![]);
    let mut elsewhere: Vec<(Follows, Between)> = vec![];
    for folder in crate::status::registered(around.cache) {
        let repository = name_of(&folder);
        let remotes = published(&folder);
        for target in targets(&folder, &remotes) {
            let Some(commit) = named(&folder, &target, &remotes).into_iter().next() else {
                continue;
            };
            // Another checkout of a repository has its channels too.
            if !seen.insert((target.clone(), commit.clone())) {
                continue;
            }
            let found = change(&Asked {
                repository: &folder,
                state: &folder.join(".provable"),
                target: &target,
                commit: &commit,
                cache: Some(around.cache),
                deploy: around.deploy,
                machines: around.machines,
                takers: &[],
                signed_by: &[],
                declared: &around.machine.followers(&folder),
                channels: &remotes,
                fetched: &fetched,
            });
            let newest = Newest {
                repository: repository.clone(),
                target,
                commit,
                subject: found.subject.clone(),
            };
            for (stage, part) in found
                .stages
                .iter()
                .filter(|stage| ["taken", "deployed"].contains(&stage.stage))
                .flat_map(|stage| stage.parts.iter().map(|part| (stage.stage, part)))
            {
                // A repository is heard by its records here and by its own word.
                // Another machine's status names it behind that machine.
                let who = part.who.split(", as it says").next().unwrap_or(&part.who);
                let who = match stage {
                    "taken" => who.rsplit(": ").next().unwrap_or(who),
                    _ => who,
                }
                .to_owned();
                let by = match &part.follows {
                    Some(Follows::Repository(by)) => Some(by),
                    _ => None,
                };
                takes.extend(by.map(|by| (repository.clone(), by.clone())));
                if stage == "taken" {
                    takes.insert((repository.clone(), who.clone()));
                    if !matches!(part.state, State::NotSeen | State::Unread) {
                        heard.insert((repository.clone(), who.clone()));
                    }
                }
                if matches!(part.state, State::Done | State::NotSeen) {
                    continue;
                }
                let one = Between {
                    newest: newest.clone(),
                    stage,
                    state: part.state,
                    at: part.at.clone(),
                    said: part.said.clone(),
                    act: act(stage, part.state, &who, &repository, by.map(String::as_str)),
                    who,
                };
                match &part.follows {
                    Some(follows) => elsewhere.push((follows.clone(), one)),
                    None => between.push(one),
                }
            }
            // What a remote may have admitted since is behind nothing seen here.
            for (remote, why) in remotes
                .iter()
                .filter_map(|remote| Some((&remote.remote, remote.channels.as_ref().err()?)))
            {
                between.push(Between {
                    newest: newest.clone(),
                    stage: "published",
                    who: format!("{repository}'s {remote}"),
                    state: State::Unread,
                    at: None,
                    said: format!("it may have admitted a later commit, but {why}"),
                    act: act("published", State::Unread, "", &repository, None),
                });
            }
            channels.push(newest);
        }
    }
    // What follows another channel is said under that one, where it was looked at: another
    // target's of the repository; or another repository's, where its take was heard of too, for
    // that take or its own channel says the rest.
    let rest = elsewhere.into_iter().filter(|(follows, one)| {
        let repository = &one.newest.repository;
        !match follows {
            Follows::Target(target) => channels
                .iter()
                .any(|newest: &Newest| newest.repository == *repository && newest.target == *target),
            Follows::Repository(by) => {
                channels.iter().any(|newest| newest.repository == *by)
                    && heard.contains(&(repository.clone(), by.clone()))
            }
        }
    });
    between.extend(rest.map(|(_, one)| one));

    let depths = depths(&takes);
    let depth = |repository: &str| depths.get(repository).copied().unwrap_or(0);
    channels.sort_by_key(|newest| depth(&newest.repository));
    // What is held comes before what moves by itself, among what waits on nothing nearer.
    between.sort_by_key(|one: &Between| (depth(&one.newest.repository), one.state != State::Held));
    let mut said: BTreeSet<(Newest, &str, String)> = BTreeSet::new();
    between.retain(|one| said.insert((one.newest.clone(), one.stage, one.who.clone())));

    let any = |state: State| between.iter().any(|one| one.state == state);
    let stands = [State::Held, State::Waiting, State::Unread]
        .into_iter()
        .find(|state| any(*state))
        .unwrap_or(match channels.is_empty() {
            true => State::NotSeen,
            false => State::Done,
        });
    Converged {
        schema: SCHEMA,
        stands,
        channels,
        between,
    }
}

fn name_of(folder: &Path) -> String {
    match folder.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => folder.display().to_string(),
    }
}

/// What was found, for a person: a line for each channel all have come to, and for each thing
/// that is not there, what it is behind, what it says and whose it is to act.
pub fn said(found: &Converged) -> Vec<String> {
    let short = |commit: &str| commit.chars().take(12).collect::<String>();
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
        }
    }
    let count = |state: State| found.between.iter().filter(|one| one.state == state).count();
    lines.push(match found.stands {
        State::Done => format!("converged: {} channels, as far as was asked", found.channels.len()),
        State::Held => format!(
            "held: {} by something that wants a commit or a person, {} on their way",
            count(State::Held),
            count(State::Waiting)
        ),
        State::Waiting => format!("still moving: {} on their way, none held", count(State::Waiting)),
        State::Unread => format!("not known: {} could not be looked at", count(State::Unread)),
        State::NotSeen => "not known: no repository that has run on this machine has a channel".into(),
    });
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
    let machine = crate::machine::known();
    let mut before: Option<Vec<String>> = None;
    loop {
        let asked = |host: &String| (host.clone(), crate::reach::status(host));
        let found = converge(&Around {
            cache: &options.cache,
            deploy: options.deploy.as_deref(),
            machines: &options.machines.iter().map(asked).collect::<Vec<_>>(),
            machine: &machine,
        });
        if before.is_none() && found.between.iter().any(|one| one.state == State::Waiting) {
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
