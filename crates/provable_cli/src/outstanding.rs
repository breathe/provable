//! `provable show due`: of the checks a target requires of a commit, which have passed, which
//! are asked for and what holds each, and which nobody has asked for (docs/design.md,
//! Evidence gathered later).
//!
//! It judges as the gate does ([`crate::gate::Judging`]) and runs nothing: what is due is
//! what a gate would now find unmet. For each of those it says how long it has been put off,
//! as the number of commits since the check was last met: by an admission the channel names
//! or this machine recorded, or by a machine's answer to a request.

use crate::channel::{self, Standing};
use crate::gate::{GateOptions, Judging, names, place_of, target_at};
use crate::nix::{Nix, Target};
use crate::shared::{Place, Shared};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

/// How many commits back a check's last pass is looked for.
const BACK: usize = 1000;

/// Where one required check of a commit stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Passed,
    /// Not passed, and no machine is known to have been asked for it.
    NotAsked,
    /// Asked for, and no machine has said it has the request.
    Asked {
        since: String,
    },
    /// A machine has the request, since when, and waits on what.
    Waits {
        at: String,
        on: String,
    },
    /// A machine took the request, when, and has not answered.
    Taken {
        at: String,
    },
    /// A machine answered, when, that it does not pass there, and why.
    Refused {
        at: String,
        why: String,
    },
    /// Of another system, with no pass read here, and what would say more could not be read.
    Unknown,
}

/// One required check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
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

/// Where each check `options`' target requires of its commit stands.
pub fn outstanding(nix: &dyn Nix, options: &GateOptions) -> Result<Outstanding, String> {
    let (commit, at, target) = target_at(nix, options)?;
    let local = nix.system()?;
    let mut unread = vec![];
    let place = match target.pass_keys.is_empty() {
        true => None,
        false => match place_of(nix, options, &at, &target) {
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
            let read = channel::requests(&options.flake, project, &options.target, remote, &target.channel_keys);
            read.unwrap_or_else(|why| {
                unread.push(format!("what is asked for: {why}"));
                vec![]
            })
        }
        _ => vec![],
    };
    let blind = !unread.is_empty();
    let mut steps = vec![];
    for requirement in requirements {
        let (system, name) = (requirement.system, requirement.name);
        let state = if requirement.met {
            State::Passed
        } else if blind && system != local {
            // A look that failed saw nothing, which is not that nothing is there.
            State::Unknown
        } else {
            // Of several requests for it, the newest.
            let newest = requests
                .iter()
                .filter(|request| request.commit == commit && names(&request.checks, &name))
                .max_by_key(|request| request.made);
            let state = match (newest, place) {
                (None, _) => State::NotAsked,
                (Some(request), None) => State::Asked {
                    since: request.said_when(),
                },
                (Some(request), Some(place)) => {
                    asked(place, &options.target, request, &system, &name).unwrap_or_else(|why| {
                        let why = format!("what {system} says of a request: {why}");
                        if !unread.contains(&why) {
                            unread.push(why);
                        }
                        State::Unknown
                    })
                }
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

/// What became of `request` on the machine of `system`, of the check `name`.
fn asked(place: &Place, target: &str, request: &Standing, system: &str, name: &str) -> Result<State, String> {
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
    let after = |at: &str| crate::sample::millis(at).is_some_and(|at| at / 1000 >= request.made);
    Ok(match answers.last().filter(|answer| after(&answer.at)) {
        Some(answer) => {
            let unmet = answer
                .unmet
                .iter()
                .find(|unmet| unmet.kind == "check" && unmet.name == name);
            State::Refused {
                at: answer.at.clone(),
                why: unmet.map_or_else(
                    || "it says nothing against it, and no pass of it can be read here".to_owned(),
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
    let before = channel::before(&options.flake, commit, BACK);
    let published: BTreeSet<String> = crate::change::admitted(&options.flake, &options.target)
        .into_iter()
        .collect();
    // An admission is of all the target required then, which may not have been this check.
    let required = |then: &str| -> Option<Target> {
        let at = at.replace(commit, then);
        nix.targets(&at).ok()?.remove(&options.target)
    };
    let mut asked_channel = false;
    for (index, then) in before.iter().enumerate() {
        let ago = index + 1;
        let mut passed: BTreeSet<(String, String)> = here(&options.state, &options.target, then);
        if published.contains(then) && !asked_channel {
            asked_channel = true;
            for (system, checks) in required(then).map(|target| target.checks).unwrap_or_default() {
                passed.extend(checks.into_iter().map(|check| (system.clone(), check)));
            }
        }
        for request in requests.iter().filter(|request| request.commit == *then) {
            for step in steps.iter().filter(|step| names(&request.checks, &step.name)) {
                let answers =
                    place.and_then(|place| place.answers(&options.target, request.about(), &step.system).ok());
                let met = answers.iter().flatten().last().is_some_and(|answer| {
                    !answer
                        .unmet
                        .iter()
                        .any(|unmet| unmet.kind == "check" && unmet.name == step.name)
                });
                if met {
                    passed.insert((step.system.clone(), step.name.clone()));
                }
            }
        }
        for step in steps.iter_mut() {
            let had = passed
                .iter()
                .any(|(system, check)| *system == step.system && names(std::slice::from_ref(check), &step.name));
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

/// The checks an admission recorded in `state` found met at `commit`, whatever it decided.
fn here(state: &Path, target: &str, commit: &str) -> BTreeSet<(String, String)> {
    let mut met = BTreeSet::new();
    let folder = state.join("admissions").join(target).join(commit);
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let record: Option<serde_json::Value> = fs::read(entry.path())
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok());
        for requirement in record
            .iter()
            .flat_map(|record| record["requirements"].as_array())
            .flatten()
        {
            if requirement["kind"] == "check"
                && requirement["met"] == true
                && let (Some(system), Some(name)) = (requirement["system"].as_str(), requirement["name"].as_str())
            {
                met.insert((system.to_owned(), name.to_owned()));
            }
        }
    }
    met
}

/// Whether every check has passed. None when none is known not to have, and one is unknown.
pub fn passed(outstanding: &Outstanding) -> Option<bool> {
    let any = |of: fn(&State) -> bool| outstanding.steps.iter().any(|step| of(&step.state));
    if any(|state| !matches!(state, State::Passed | State::Unknown)) {
        return Some(false);
    }
    (!any(|state| *state == State::Unknown)).then_some(true)
}

/// What a person reads: a line for all that passed, and one for each check that has not.
pub fn said(target: &str, outstanding: &Outstanding) -> Vec<String> {
    let steps = &outstanding.steps;
    let passed = steps.iter().filter(|step| step.state == State::Passed).count();
    let mut lines = vec![format!(
        "{target} at {}: {passed} of the {} checks it requires have passed",
        outstanding.commit,
        steps.len()
    )];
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
        let last = match &step.last {
            Some((commit, 1)) => format!("passed one commit ago, at {}", &commit[..12.min(commit.len())]),
            Some((commit, ago)) => format!("passed {ago} commits ago, at {}", &commit[..12.min(commit.len())]),
            None => "no earlier pass is known".to_owned(),
        };
        // Where it can run is said beside what is happening to it, and neither hides the other.
        let runs = match here && step.state != State::NotAsked {
            true => ", which runs here too",
            false => "",
        };
        lines.push(format!("{word}: {} ({}{runs}){more}; {last}", step.name, step.system));
    }
    lines.extend(outstanding.unread.iter().map(|why| format!("could not look: {why}")));
    lines
}
