//! `show`, `sample` and `converge`: what was recorded, read and said.

use crate::{Done, NOT_NOW, ended, say, zero_if};
use provable_cli::asked::{ChangeAsked, ShowAsked};
use provable_cli::deploy;
use provable_cli::gate::GateOptions;
use provable_cli::nix::NixCli;
use provable_cli::{eprintln, evidence, println};
use provable_observation::{costs, keys};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

pub fn command(asked: ShowAsked) -> ExitCode {
    let done = ExitCode::SUCCESS;
    match asked {
        ShowAsked::Status { folders, cache, json } => show_status(&folders, cache, json),
        ShowAsked::Taken { input, folders, json } => show_taken(&input, &folders, json),
        ShowAsked::Signal { state, runs, json } => ended("show signal", show_signal(&state, runs, json)),
        ShowAsked::Change(asked) => ended("show change", show_change(asked)),
        ShowAsked::Due(options) => ended("show due", show_due(&options)),
        ShowAsked::Evidence(options, lean, json) => ended("show evidence", show_evidence(&options, lean, json)),
        ShowAsked::Run { state, run, json } => ended("show run", show_run(&state, &run, json)),
        ShowAsked::Attempt {
            flake,
            state,
            target,
            name,
            json,
        } => ended(
            "show attempt",
            show_attempt(&flake, &state, &target, name.as_deref(), json),
        ),
        ShowAsked::Costs {
            check: Some(check),
            state,
            runs,
            json,
        } => {
            let costs = costs::of_check(&state, runs, &check);
            say(json, &costs, || costs::check_said(&costs, &state));
            done
        }
        ShowAsked::Costs { state, runs, json, .. } => {
            let costs = costs::costs(&state, runs);
            say(json, &costs, || costs::said(&costs, &state));
            done
        }
        ShowAsked::Keys { state, runs, json } => {
            let keys = keys::keys(&state, runs);
            say(json, &keys, || keys::said(&keys, &state));
            done
        }
    }
}

fn show_signal(state: &Path, runs: usize, json: bool) -> Done {
    let (signals, unread) = provable_observation::signal::runs(state, runs)?;
    let report = provable_observation::signal::json(state, &signals, &unread);
    say(json, &report, || vec![provable_observation::signal::said(&report)]);
    Ok(ExitCode::SUCCESS)
}

/// Where the repositories in `folders` stand, or, when none is named, every one that has run
/// on this machine.
fn show_status(folders: &[PathBuf], cache: Option<PathBuf>, json: bool) -> ExitCode {
    use provable_cli::status::Level;
    let cache = cache.or_else(provable_cli::cache::CacheConfig::default_root);
    let now = provable_observe::now_ms();
    let deploy = deploy::default_root();
    let registered = cache.as_deref().map(provable_cli::status::registered);
    let folders = match folders.is_empty() {
        true => registered.unwrap_or_default(),
        false => folders.to_vec(),
    };
    let status = provable_cli::status::status_with(&folders, cache.as_deref(), deploy.as_deref(), now);
    say(json, &status, || provable_cli::status::said(&status));
    match status.level {
        Level::Ok => ExitCode::SUCCESS,
        Level::Attention => ExitCode::from(NOT_NOW),
        Level::Failing => ExitCode::from(1),
    }
}

fn show_taken(input: &str, folders: &[PathBuf], json: bool) -> ExitCode {
    use provable_cli::stands::{Stands, stands_said, taken, taken_json};
    let (newest, stands) = taken(input, folders);
    say(json, &taken_json(input, newest.as_deref(), &stands), || {
        let first = match &newest {
            Some(commit) => format!("the newest commit of {input} a take here is of is {commit}"),
            None => format!("no take of {input} is recorded here"),
        };
        let each = stands
            .iter()
            .map(|(folder, stands)| format!("  {}", stands_said(folder, stands)));
        std::iter::once(format!("provable show taken: {first}"))
            .chain(each)
            .collect()
    });
    zero_if(stands.iter().all(|(_, stands)| matches!(stands, Stands::At(_))))
}

pub fn say_sample(found: Result<serde_json::Value, String>) -> ExitCode {
    match found {
        Ok(found) => {
            eprintln!("{}", provable_observation::sample::first_line(&found));
            say(true, &found, Vec::new);
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("provable sample: {why}");
            ExitCode::FAILURE
        }
    }
}

pub fn sample_there(machine: &str, words: &[String]) -> ExitCode {
    use provable_cli::reach::{NOT_REACHED, command};
    let ended = command(machine, words)
        .and_then(|mut command| command.status().map_err(|error| format!("ssh {machine}: {error}")));
    match ended.map(|status| status.code()) {
        // What it printed is that machine's answer, and so is how it ended.
        Ok(Some(code)) if code != NOT_REACHED => return ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Ok(_) => eprintln!(
            "provable sample: {machine} was not reached, or was lost before it answered: this says nothing of the run"
        ),
        Err(why) => eprintln!("provable sample: {machine} could not be asked: {why}"),
    }
    ExitCode::from(NOT_REACHED as u8)
}

/// The target a change is read of when none is said: the one judged here, or published by a
/// remote.
fn only_target(state: &Path, channels: &[provable_cli::change::Published]) -> Result<String, String> {
    let judged = provable_observation::admissions::targets(state);
    let published = channels
        .iter()
        .filter_map(|published| published.channels.as_ref().ok())
        .flatten()
        .map(|(target, _)| target.clone());
    let mut targets: std::collections::BTreeSet<String> = judged.into_iter().chain(published).collect();
    match targets.len() {
        0 | 1 => Ok(targets.pop_first().unwrap_or_else(|| "main".into())),
        _ => Err(format!(
            "this repository's targets are {}: say which with --target",
            targets.into_iter().collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Where one change stands, waited for when asked; or the board of the newest ones.
fn show_change(asked: ChangeAsked) -> Done {
    use provable_cli::brought::Fetched;
    use provable_cli::change::{Asked, Change, Published, State, board, change, moved, published, recent, said};
    let flake = &asked.flake;
    let whole = provable_supervise::git::tip(flake, &format!("{}^{{commit}}", asked.commit))
        .ok_or_else(|| format!("{:?} names no commit of {}", asked.commit, flake.display()))?;
    let mut channels = published(flake);
    let target = match &asked.target {
        Some(target) => target.clone(),
        None => only_target(&asked.state, &channels)?,
    };
    let cache = asked
        .cache
        .clone()
        .or_else(provable_cli::cache::CacheConfig::default_root);
    let deploy = deploy::default_root();
    // Who takes this repository, and by which keys, as the machine's file says.
    let declared = provable_cli::machine::known().followers(flake);
    // Another machine's word for what it deploys and takes: its own status.
    type Said = Vec<(String, Result<serde_json::Value, String>)>;
    let ask = || -> Said {
        let machines = asked.machines.iter();
        machines
            .map(|machine| (machine.clone(), provable_cli::reach::status(machine)))
            .collect()
    };
    let read = |commit: &str, channels: &[Published], said_by: &Said, fetched: &Fetched| -> Change {
        change(&Asked {
            repository: flake,
            state: &asked.state,
            target: &target,
            commit,
            cache: cache.as_deref(),
            deploy: deploy.as_deref(),
            machines: said_by,
            takers: &asked.takers,
            signed_by: &asked.signed_by,
            declared: &declared,
            channels,
            fetched,
        })
    };
    let now = || provable_steps::timestamp(std::time::SystemTime::now());
    // The board: the newest changes, each read as one is, with every machine asked once for
    // all of them; as a page, or as the documents it is drawn from.
    if let Some(count) = asked.board {
        let (said_by, fetched) = (ask(), Fetched::default());
        let changes: Vec<Change> = recent(flake, count)
            .iter()
            .map(|commit| read(commit, &channels, &said_by, &fetched))
            .collect();
        let of = flake
            .canonicalize()
            .ok()
            .and_then(|folder| folder.file_name().map(|name| name.to_string_lossy().into_owned()))
            .unwrap_or_else(|| flake.display().to_string());
        say(asked.json, &changes, || {
            vec![board(&changes, &format!("{of}, target {target}"), &now())]
        });
        return Ok(ExitCode::SUCCESS);
    }
    let began = std::time::Instant::now();
    let mut before: Option<Change> = None;
    let found = loop {
        let found = read(&whole, &channels, &ask(), &Fetched::default());
        // A change that waits may yet move, and one that could not be looked at may yet be;
        // one that is done or held will not.
        if !found.stands.unsettled() || began.elapsed().as_secs() >= asked.wait {
            break found;
        }
        // What the wait sees, on standard error as it sees it: all of it at first, then what
        // changed.
        let news = match &before {
            None => said(&found),
            Some(before) => moved(before, &found),
        };
        if !news.is_empty() {
            eprintln!("at {}:", now());
            news.iter().for_each(|line| eprintln!("{line}"));
        }
        before = Some(found);
        std::thread::sleep(std::time::Duration::from_secs(5));
        channels = published(flake);
    };
    say(asked.json, &found, || said(&found));
    Ok(zero_if(matches!(found.stands, State::Done)))
}

pub fn converge(cache: PathBuf, machines: Vec<String>, hints: Vec<String>, wait: u64, json: bool) -> Done {
    use provable_cli::change::State;
    use provable_cli::converge;
    let options = converge::Options {
        cache,
        deploy: deploy::default_root(),
        machines,
        hints,
        wait: std::time::Duration::from_secs(wait),
    };
    let found = converge::wait(&provable_cli::nix::NixCli, &options, &mut |line| eprintln!("{line}"));
    say(json, &found, || converge::said(&found));
    Ok(match found.stands {
        State::Done => ExitCode::SUCCESS,
        State::Held => ExitCode::from(1),
        State::Waiting => ExitCode::from(NOT_NOW),
        State::Unread | State::NotSeen => ExitCode::from(2),
    })
}

fn show_evidence(options: &evidence::Options, lean: Option<PathBuf>, json: bool) -> Done {
    let chain = evidence::gather(options)?;
    if let Some(file) = &lean {
        std::fs::write(file, evidence::lean(&chain)).map_err(|error| format!("{}: {error}", file.display()))?;
    }
    say(json, &evidence::json(&chain), || evidence::said(&chain));
    Ok(zero_if(evidence::complete(&chain)))
}

fn show_due(options: &GateOptions) -> Done {
    use provable_cli::outstanding::{outstanding, passed, said};
    let outstanding = outstanding(&NixCli, options)?;
    for line in said(&options.target, &outstanding) {
        println!("{line}");
    }
    Ok(passed(&outstanding).map_or(ExitCode::from(2), zero_if))
}

fn show_run(state: &Path, run: &str, json: bool) -> Done {
    let Some(view) = provable_cli::run_view::read(state, run)? else {
        eprintln!("provable show run: no run {run} is recorded here");
        return Ok(ExitCode::from(1));
    };
    if json {
        let bytes = provable_records::encode(&view).map_err(|e| e.to_string())?;
        println!("{}", String::from_utf8_lossy(&bytes));
    } else {
        println!("{}", view.said());
    }
    Ok(ExitCode::SUCCESS)
}

fn show_attempt(flake: &Path, state: &Path, target: &str, name: Option<&str>, json: bool) -> Done {
    let Some(shown) = provable_cli::attempt::show(flake, state, target, name)? else {
        println!("provable show attempt: no such attempt on {target} is recorded here");
        return Ok(ExitCode::from(1));
    };
    match json {
        true => {
            let record = provable_records::encode(&shown).map_err(|error| error.to_string())?;
            println!("{}", String::from_utf8_lossy(&record));
        }
        false => println!("provable show attempt: {}", shown.said()),
    }
    Ok(ExitCode::SUCCESS)
}
