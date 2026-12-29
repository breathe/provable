//! What only reads records: `provable show …`, `status` and `sample`, read.

use super::{Request, SHOWN, cache_root, of_commit, place, state};
use crate::deploy;
use crate::gate::GateOptions;
use crate::given::Given;
use std::path::{Path, PathBuf};

/// `provable show …`, and `provable status`.
pub enum ShowAsked {
    /// Where one change stands: `show change`.
    Change(ChangeAsked),
    /// Where the time of the checks recorded in a state folder goes, or what each run of
    /// one of them cost.
    Costs {
        check: Option<String>,
        state: PathBuf,
        runs: usize,
        json: bool,
    },
    /// How right each check's key has been, from what a state folder recorded.
    Keys { state: PathBuf, runs: usize, json: bool },
    /// Where each check a target requires of a commit stands: `show due`.
    Due(GateOptions),
    /// The records behind a commit, read together; and a file to write the chain to as a
    /// Lean term.
    /// The options, the file Lean is given the chain in, and whether it is said as JSON.
    Evidence(crate::evidence::Options, Option<PathBuf>, bool),
    /// One run and its steps, from its own records: `show run`.
    Run { state: PathBuf, run: String, json: bool },
    Attempt {
        flake: PathBuf,
        state: PathBuf,
        target: String,
        name: Option<String>,
        json: bool,
    },
    /// How long the newest runs took to say something, and where that time went.
    Signal { state: PathBuf, runs: usize, json: bool },
    /// Where each of some repositories is with the newest commit of an input any took.
    Taken {
        input: String,
        folders: Vec<PathBuf>,
        /// Said as one JSON document, for a program.
        json: bool,
    },
    Status {
        folders: Vec<PathBuf>,
        cache: Option<PathBuf>,
        json: bool,
    },
}

/// `show change`, and `show board`.
pub struct ChangeAsked {
    pub flake: PathBuf,
    pub state: PathBuf,
    pub cache: Option<PathBuf>,
    pub target: Option<String>,
    pub commit: String,
    /// For `show board`: how many of the newest changes the page shows.
    pub board: Option<usize>,
    pub machines: Vec<String>,
    pub takers: Vec<String>,
    pub signed_by: Vec<String>,
    /// How many seconds a change that waits is waited for.
    pub wait: u64,
    pub json: bool,
}

/// The folders a report is of: the one it is typed in when none is.
fn folders(words: impl IntoIterator<Item = String>) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = words.into_iter().map(PathBuf::from).collect();
    if folders.is_empty() {
        folders.push(".".into());
    }
    folders
}

pub(super) fn status(mut given: Given) -> Result<ShowAsked, String> {
    Ok(ShowAsked::Status {
        json: given.flag("--json"),
        cache: given.path("--cache")?,
        folders: given.words()?.into_iter().map(PathBuf::from).collect(),
    })
}

pub(super) fn show(view: &str, mut given: Given) -> Result<ShowAsked, String> {
    match view {
        "change" | "board" => {
            let board = view == "board";
            let (flake, state) = place(&mut given)?;
            Ok(ShowAsked::Change(ChangeAsked {
                state,
                flake,
                cache: given.path("--cache")?,
                target: given.text("--target")?,
                machines: given.all("--machine")?,
                takers: given.all("--taker")?,
                signed_by: given.all("--signed-by")?,
                json: given.flag("--json"),
                // The board is the same reading, for the newest changes, as a page.
                board: match board {
                    true => Some(given.above_zero("--changes")?.unwrap_or(10)),
                    false => None,
                },
                wait: match board {
                    true => 0,
                    false => given.seconds("--wait")?.unwrap_or(0),
                },
                commit: match board {
                    true => given.nothing_more().map(|()| None)?,
                    false => given.at_most_one("commit")?,
                }
                .unwrap_or_else(|| "HEAD".into()),
            }))
        }
        "due" => {
            let (flake, state) = place(&mut given)?;
            let mut options = of_commit(&mut given, flake, state, cache_root(None)?)?;
            options.target = given.one("one target")?;
            Ok(ShowAsked::Due(options))
        }
        "taken" => {
            let json = given.flag("--json");
            let (input, words) = given.one_and_more("a flake input")?;
            Ok(ShowAsked::Taken {
                input,
                folders: folders(words),
                json,
            })
        }
        "costs" => Ok(ShowAsked::Costs {
            state: state(&mut given, Path::new(""))?,
            runs: given.above_zero("--runs")?.unwrap_or(provable_observation::costs::RUNS),
            json: given.flag("--json"),
            check: given.at_most_one("check")?,
        }),
        "keys" => {
            let request = ShowAsked::Keys {
                state: state(&mut given, Path::new(""))?,
                runs: given.above_zero("--runs")?.unwrap_or(provable_observation::keys::RUNS),
                json: given.flag("--json"),
            };
            given.nothing_more()?;
            Ok(request)
        }
        "signal" => {
            let (_, state) = place(&mut given)?;
            let request = ShowAsked::Signal {
                state,
                runs: given
                    .above_zero("--runs")?
                    .unwrap_or(provable_observation::signal::RUNS),
                json: given.flag("--json"),
            };
            given.nothing_more()?;
            Ok(request)
        }
        "evidence" => {
            let (flake, state) = place(&mut given)?;
            let lean = given.path("--lean")?;
            let json = given.flag("--json");
            let mut options = crate::evidence::Options {
                flake,
                state,
                target: String::new(),
                commit: given.text("--rev")?,
                shared: given.flag("--shared"),
            };
            options.target = given.one("one target")?;
            Ok(ShowAsked::Evidence(options, lean, json))
        }
        "run" => {
            let (_, state) = place(&mut given)?;
            let json = given.flag("--json");
            let run = given.one("one run")?;
            Ok(ShowAsked::Run { state, run, json })
        }
        "attempt" => {
            let (flake, state) = place(&mut given)?;
            let json = given.flag("--json");
            let takes = given.wrong("it takes a target, and the name of one attempt");
            let mut words = given.words()?.into_iter();
            match (words.next(), words.next(), words.next()) {
                (Some(target), name, None) => Ok(ShowAsked::Attempt {
                    flake,
                    state,
                    target,
                    name,
                    json,
                }),
                _ => Err(takes),
            }
        }
        _ => Err(format!("provable show: it shows one of {}", SHOWN.join(", "))),
    }
}

pub(super) fn sample(mut given: Given) -> Result<Request, String> {
    let machine = given.text("--machine")?;
    let there = given.typed();
    let (flake, state) = (given.path("--flake")?, given.path("--state")?);
    let deployment = given.text("--deployment")?;
    let run = given.text("--run")?;
    let report = given.flag("--report");
    // What of the run is said; its report is of the whole.
    let selector = match report {
        true => None,
        false => Some(provable_observation::sample::Selector {
            kind: given.text("--kind")?,
            after: given.number("--after")?.unwrap_or(0),
            lines: given.number("--lines")?.unwrap_or(20),
            wait: given.seconds("--wait")?,
        }),
    };
    let waits = selector.as_ref().is_some_and(|selector| selector.wait.is_some());
    let wrong = |why: &str| format!("provable sample: {why}");
    let check = given.one("one check, or a deployment's step (deploy or verify)")?;
    // Another machine's own provable reads the run there: it is given what this one was, but
    // the machine. Its working folder is no checkout, so one is named.
    if let Some(machine) = machine {
        if flake.is_none() && state.is_none() && deployment.is_none() {
            return Err(wrong(
                "with --machine, say what to read there: --flake or --state, a folder of that machine's, or --deployment",
            ));
        }
        let words = std::iter::once("sample".to_owned()).chain(there).collect();
        return Ok(Request::SampleThere { machine, words });
    }
    // A deployment's attempts are runs kept in its own folder: that is the state folder a
    // sample of it reads, and its step is `deploy` or `verify`.
    let state = match deployment {
        Some(_) if state.is_some() => return Err(wrong("--deployment and --state name two state folders")),
        Some(_) if !matches!(check.as_str(), "deploy" | "verify") => {
            return Err(wrong(&format!(
                "a deployment's steps are deploy and verify, not {check:?}"
            )));
        }
        Some(name) => {
            let root = deploy::default_root().ok_or_else(|| wrong("HOME is not set"))?;
            deploy::attempts(&root, &name, waits).map_err(|why| wrong(&why))?
        }
        None => state.unwrap_or_else(|| flake.unwrap_or_else(|| ".".into()).join(".provable")),
    };
    Ok(match selector {
        None => Request::SampleReport { state, check, run },
        Some(selector) => Request::Sample(provable_observation::sample::Asked {
            state,
            check,
            run,
            selector,
        }),
    })
}
