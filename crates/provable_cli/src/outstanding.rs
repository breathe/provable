//! `provable show due`: of the checks and builds a target requires of a commit, which have
//! passed or are in the binary cache, which are asked for and what holds each, and which
//! nobody has asked for (docs/design.md, Evidence gathered later).
//!
//! It judges as the gate does ([`crate::judging::Judging`]) and runs nothing: what is due is
//! what a gate would now find unmet. For each of those it says how long it has been put off,
//! as the number of commits since it was last met: by an admission the channel names
//! or this machine recorded, or by a machine's answer to a request.

use crate::gate::{GateOptions, is_held, target_at};
use crate::judging::{Judging, names};
use crate::nix::Nix;
use crate::shared::place_of;
use crate::shared::{Place, Shared};
use provable_judgement::declared::Target;
use provable_observation::admissions;
use provable_observation::request::{self, Standing};
use provable_steps::short;
use provable_supervise::git;
use std::collections::BTreeSet;
use std::path::Path;

/// How many commits back a check's last pass is looked for.
pub(crate) const BACK: usize = 1000;

/// Where one required check or build of a commit stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Or, of a build, the binary cache holds it.
    Passed,
    /// Not passed, and no machine is known to have been asked for it.
    NotAsked,
    /// Asked for, and no machine has said it has the request.
    Asked { since: String },
    /// A machine has the request, since when, and waits on what.
    Waits { at: String, on: String },
    /// A machine took the request, when, and has not answered.
    Taken { at: String },
    /// A machine answered, when, that it does not pass there, and why.
    Refused { at: String, why: String },
    /// Of another system, with no pass read here, and what would say more could not be read.
    Unknown,
}

/// One required check or build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// `check` or `build`, as a requirement's.
    pub kind: String,
    pub system: String,
    pub name: String,
    pub state: State,
    /// For one that has not passed: the commit it last passed at, and how many before this
    /// one that is. None: not within what was looked at.
    pub last: Option<(String, usize)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outstanding {
    pub commit: String,
    /// The system of the machine that looked: a check of it can run here, whatever its state.
    pub local: String,
    pub steps: Vec<Step>,
    /// What could not be looked at, and so is not said.
    pub unread: Vec<String>,
}

/// Where each check and build `options`' target requires of its commit stands.
pub fn outstanding(nix: &dyn Nix, options: &GateOptions) -> Result<Outstanding, String> {
    let (commit, at, target) = target_at(nix, options)?;
    let local = nix.system()?;
    let mut unread = vec![];
    let place = match target.pass_keys.is_empty() {
        true => None,
        false => match place_of(nix, &options.cache, &at, &target) {
            Ok((place, _)) => Some(place),
            Err(why) => {
                unread.push(format!("what other machines share: {why}"));
                None
            }
        },
    };
    let place = place.as_ref();
    let store = crate::passes::Records::new(&options.state, &options.cache_root);
    let records = Shared::new(&store, place);
    let (requirements, _) = Judging {
        nix,
        at: &at,
        commit: &commit,
        target: &target,
        local_system: &local,
        store: &store,
        records: &records,
        place,
        unshared: None,
    }
    .checks()?;
    let requests = match (&target.project, &target.channel_remote) {
        (Some(project), Some(remote)) => {
            let read = request::requests(&options.flake, project, &options.target, remote, &target.channel_keys);
            read.unwrap_or_else(|why| {
                unread.push(format!("what is asked for: {why}"));
                vec![]
            })
        }
        _ => vec![],
    };
    let blind = !unread.is_empty();
    let checks = requirements.into_iter().map(|check| {
        let met = Some(check.met);
        ("check", check.system, check.name, met)
    });
    let builds = held(nix, options, &at, &target, &mut unread).into_iter();
    let builds = builds.map(|(system, name, met)| ("build", system, name, met));
    let mut steps = vec![];
    for (kind, system, name, met) in checks.chain(builds) {
        let state = if met == Some(true) {
            State::Passed
        } else if met.is_none() || blind && system != local {
            // A look that failed saw nothing, which is not that nothing is there.
            State::Unknown
        } else {
            // Of several requests for it, the newest. One that names checks asks for no build.
            let asks = |request: &&Standing| match kind {
                "build" => request.checks.is_empty(),
                _ => names(&request.checks, &name),
            };
            let newest = requests
                .iter()
                .filter(|request| request.commit == commit)
                .filter(asks)
                .max_by_key(|request| request.made);
            let state = match (newest, place) {
                (None, _) => State::NotAsked,
                (Some(request), None) => State::Asked {
                    since: request.said_when(),
                },
                (Some(request), Some(place)) => asked(place, &options.target, request, &system, (kind, &name))
                    .unwrap_or_else(|why| {
                        let why = format!("what {system} says of a request: {why}");
                        if !unread.contains(&why) {
                            unread.push(why);
                        }
                        State::Unknown
                    }),
            };
            match state {
                // A request does not say which systems it asks, and one this machine made for
                // all of the commit asks nothing of it. What a machine of this system said it
                // has is of this system, whoever asked.
                State::Asked { .. } | State::Unknown if system == local => State::NotAsked,
                state => state,
            }
        };
        steps.push(Step {
            kind: kind.to_owned(),
            system,
            name,
            state,
            last: None,
        });
    }
    last_passed(nix, options, (&commit, &at), place, &requests, &mut steps);
    Ok(Outstanding {
        commit,
        local,
        steps,
        unread,
    })
}

/// Of each build `target` requires, by system and name: whether the binary cache holds it, as
/// the gate asks; none when that could not be asked, which `unread` then says.
fn held(
    nix: &dyn Nix,
    options: &GateOptions,
    at: &str,
    target: &Target,
    unread: &mut Vec<String>,
) -> Vec<(String, String, Option<bool>)> {
    let mut all = vec![];
    for (system, names) in target.builds.iter().filter(|(_, names)| !names.is_empty()) {
        let declared = nix.builds(at, system).and_then(|builds| {
            let applied = options.cache.apply(builds.binary_cache.clone())?;
            Ok((builds.entries, applied.cache))
        });
        for name in names {
            let met = declared.as_ref().map_err(String::clone).and_then(|(entries, cache)| {
                match entries.iter().find(|entry| entry.name == *name) {
                    Some(entry) => is_held(nix, entry, cache).map(|held| held.is_ok()),
                    // The gate says that nothing of that name is declared.
                    None => Ok(false),
                }
            });
            let met = met.inspect_err(|why| {
                let why = format!("the builds of {system}: {why}");
                if !unread.contains(&why) {
                    unread.push(why);
                }
            });
            all.push((system.clone(), name.clone(), met.ok()));
        }
    }
    all
}

/// What became of `request` on the machine of `system`, of the check or build `name`.
fn asked(
    place: &Place,
    target: &str,
    request: &Standing,
    system: &str,
    (kind, name): (&str, &str),
) -> Result<State, String> {
    let about = request.about();
    let answers = place.answers(target, about, system)?;
    let nth = answers.len() + 1;
    if let Some(note) = place.working(target, about, system, nth)? {
        return Ok(State::Taken { at: note.at });
    }
    if let Some(note) = place.waiting(target, about, system, nth)? {
        return Ok(State::Waits {
            at: note.at,
            on: note.on,
        });
    }
    // An answer from before the request was made anew is to the one before it.
    let after = |at: &str| provable_steps::millis(at).is_some_and(|at| at / 1000 >= request.made);
    Ok(match answers.last().filter(|answer| after(&answer.at)) {
        Some(answer) => {
            let unmet = answer.unmet_of(kind, name);
            State::Refused {
                at: answer.at.clone(),
                why: unmet.map_or_else(
                    || "it says nothing against it, and it cannot be read here".to_owned(),
                    |unmet| unmet.why.clone(),
                ),
            }
        }
        None => State::Asked {
            since: request.said_when(),
        },
    })
}

/// Say of each step that has not passed the newest earlier commit at which it had.
fn last_passed(
    nix: &dyn Nix,
    options: &GateOptions,
    (commit, at): (&str, &str),
    place: Option<&Place>,
    requests: &[Standing],
    steps: &mut [Step],
) {
    if steps.iter().all(|step| step.state == State::Passed) {
        return;
    }
    let before = git::before(&options.flake, commit, BACK);
    let published: BTreeSet<String> = crate::change::admitted(&options.flake, &options.target)
        .into_iter()
        .collect();
    // An admission is of all the target required then, which may not have been this.
    let required = |then: &str| -> Option<Target> {
        let at = at.replace(commit, then);
        nix.targets(&at).ok()?.remove(&options.target)
    };
    let mut asked_channel = false;
    for (index, then) in before.iter().enumerate() {
        let ago = index + 1;
        let mut passed = here(&options.state, &options.target, then);
        if published.contains(then) && !asked_channel {
            asked_channel = true;
            let then = required(then).unwrap_or_default();
            for (kind, all) in [("check", then.checks), ("build", then.builds)] {
                for (system, names) in all {
                    passed.extend(names.into_iter().map(|name| (kind.to_owned(), system.clone(), name)));
                }
            }
        }
        for request in requests.iter().filter(|request| request.commit == *then) {
            let asks = |step: &&Step| match step.kind.as_str() {
                "build" => request.checks.is_empty(),
                _ => names(&request.checks, &step.name),
            };
            for step in steps.iter().filter(asks) {
                let answers =
                    place.and_then(|place| place.answers(&options.target, request.about(), &step.system).ok());
                let met = answers
                    .iter()
                    .flatten()
                    .last()
                    .is_some_and(|answer| answer.unmet_of(&step.kind, &step.name).is_none());
                if met {
                    passed.insert((step.kind.clone(), step.system.clone(), step.name.clone()));
                }
            }
        }
        for step in steps.iter_mut() {
            let had = passed.iter().any(|(kind, system, name)| {
                (kind, system) == (&step.kind, &step.system) && names(std::slice::from_ref(name), &step.name)
            });
            if had && step.last.is_none() && step.state != State::Passed {
                step.last = Some((then.clone(), ago));
            }
        }
        if steps
            .iter()
            .all(|step| step.state == State::Passed || step.last.is_some())
        {
            return;
        }
    }
}

/// The checks and builds an admission recorded in `state` found met at `commit`, whatever it
/// decided: each by its kind, system and name.
fn here(state: &Path, target: &str, commit: &str) -> BTreeSet<(String, String, String)> {
    let requirements = admissions::of(state, target, commit)
        .into_iter()
        .flat_map(|(_, admission)| admission.requirements);
    let met = requirements.filter(|requirement| requirement.met && ["check", "build"].contains(&&*requirement.kind));
    met.map(|requirement| (requirement.kind, requirement.system, requirement.name))
        .collect()
}

/// Whether every check has passed and every build is there. None when none is known not to,
/// and one is unknown.
pub fn passed(outstanding: &Outstanding) -> Option<bool> {
    let any = |of: fn(&State) -> bool| outstanding.steps.iter().any(|step| of(&step.state));
    if any(|state| !matches!(state, State::Passed | State::Unknown)) {
        return Some(false);
    }
    (!any(|state| *state == State::Unknown)).then_some(true)
}

/// What a person reads: a line for all that passed, and one for each check or build that has
/// not.
pub fn said(target: &str, outstanding: &Outstanding) -> Vec<String> {
    let steps = &outstanding.steps;
    // How many of a kind there are, and how many of those have passed.
    let count = |kind: &str| {
        let of = steps.iter().filter(|step| step.kind == kind);
        let passed = of.clone().filter(|step| step.state == State::Passed).count();
        (passed, of.count())
    };
    let ((passed, checks), (held, builds)) = (count("check"), count("build"));
    let mut stands = vec![];
    if checks > 0 || builds == 0 {
        stands.push(format!("{passed} of the {checks} checks it requires have passed"));
    }
    if builds > 0 {
        stands.push(format!(
            "the binary cache holds {held} of the {builds} builds it requires"
        ));
    }
    let mut lines = vec![format!("{target} at {}: {}", outstanding.commit, stands.join(", and "))];
    for step in steps {
        let here = step.system == outstanding.local;
        let (word, more) = match &step.state {
            State::Passed => continue,
            State::NotAsked if here => ("due here", String::new()),
            State::NotAsked => ("not asked", String::new()),
            State::Unknown => ("not known", String::new()),
            State::Asked { since } => (
                "asked",
                format!(" at {since}, and no machine has said it has the request"),
            ),
            State::Waits { at, on } => ("waits", format!(" since {at}, when {on}")),
            State::Taken { at } => ("taken", format!(" at {at}, and not answered yet")),
            State::Refused { at, why } => ("refused", format!(" at {at}: {why}")),
        };
        let (what, had, none) = match step.kind.as_str() {
            "build" => ("build ", "was built", "no earlier build is known"),
            _ => ("", "passed", "no earlier pass is known"),
        };
        let last = match &step.last {
            Some((commit, 1)) => format!("{had} one commit ago, at {}", short(commit)),
            Some((commit, ago)) => format!("{had} {ago} commits ago, at {}", short(commit)),
            None => none.to_owned(),
        };
        // Where it can run is said beside what is happening to it, and neither hides the other.
        let runs = match here && step.state != State::NotAsked {
            true => ", which runs here too",
            false => "",
        };
        lines.push(format!(
            "{word}: {what}{} ({}{runs}){more}; {last}",
            step.name, step.system
        ));
    }
    lines.extend(outstanding.unread.iter().map(|why| format!("could not look: {why}")));
    lines
}
