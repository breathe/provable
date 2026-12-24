//! `show`, `sample` and `converge`: what was recorded, read and said.

use crate::{Done, NOT_NOW, say, zero_if};
use provable_cli::asked::{ChangeAsked, told_to_look};
use provable_cli::deploy;
use provable_cli::gate::GateOptions;
use provable_cli::nix::NixCli;
use provable_cli::{eprintln, println};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The chain behind a commit, link by link; its exit status.
pub fn say_evidence(chain: &provable_cli::evidence::Chain) -> ExitCode {
    use provable_cli::evidence::{complete, gaps};
    let start = |key: &str| key.chars().take(12).collect::<String>();
    let whole = complete(chain);
    println!(
        "provable show evidence: {} at {}: {}",
        chain.target,
        chain.commit,
        if whole { "complete" } else { "not complete" }
    );
    println!(
        "  {}: {}{}",
        chain.admission,
        if chain.admitted { "admitted" } else { "refused" },
        if chain.require_confined {
            "; the target takes only passes made under provable's own confinement"
        } else {
            ""
        }
    );
    for requirement in &chain.requirements {
        let stands = match &requirement.pass {
            None => requirement.said.clone().unwrap_or_default(),
            Some(pass) => {
                let again = match (pass.runs, pass.failed) {
                    (0, _) => "never run again".to_owned(),
                    (1, 0) => "ran again once and passed".to_owned(),
                    (runs, 0) => format!("ran again {runs} times and passed each"),
                    (runs, failed) if pass.newest_failed => {
                        format!("ran again {runs} times, {failed} failed, the newest among them")
                    }
                    (runs, failed) => format!("ran again {runs} times, {failed} failed, the newest passed"),
                };
                // Of those, the runs another machine saw, shared signed; and what could
                // not be read of what other machines shared.
                let again = match (pass.elsewhere, &pass.unseen) {
                    (0, None) => again,
                    (elsewhere, None) => format!("{again} ({elsewhere} of them on another machine, shared signed)"),
                    (_, Some(why)) => format!("{again}; what other machines saw of it could not be read: {why}"),
                };
                match (&pass.held, &pass.signed_by) {
                    (Some(_), _) => format!(
                        "pass {} (run {}) {}, {}; {again}",
                        start(&pass.named),
                        pass.run.as_deref().unwrap_or_default(),
                        match (&pass.read_from, &pass.signed_by) {
                            (Some(from), Some(signer)) => format!(
                                "made on another machine, read from {from} and its signature by {} checked here",
                                provable_cli::shared::short(signer)
                            ),
                            _ => "read here".to_owned(),
                        },
                        match pass.confined.as_deref() {
                            Some("provable") => "made under provable's confinement",
                            Some("inherited") => "made inside a sandbox around provable",
                            Some(_) => "made where nothing confined it",
                            None => "a host check's",
                        }
                    ),
                    (None, Some(signer)) => format!(
                        "pass {} not read here: made on another machine, taken signed by {} (--shared reads it and checks that)",
                        start(&pass.named),
                        provable_cli::shared::short(signer)
                    ),
                    (None, None) => format!("pass {} is not among this machine's records", start(&pass.named)),
                }
            }
        };
        println!(
            "  {}: {}; {stands}",
            requirement.name,
            if requirement.met { "met" } else { "not met" }
        );
        // What an observer saw of its command, the newest time it was run again watched:
        // the files outside the step's own folders, the store and the system's, by folder.
        if let Some(observed) = requirement.pass.iter().find_map(|pass| pass.observed.as_ref()) {
            let mut folders: Vec<(&String, &usize)> = observed.outside.iter().collect();
            folders.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
            let shown: Vec<String> = folders
                .iter()
                .take(6)
                .map(|(folder, opens)| format!("{folder} {opens}"))
                .collect();
            let mut short = vec![];
            if observed.unresolved > 0 {
                short.push(format!("{} of its opens could not be placed", observed.unresolved));
            }
            if observed.lost {
                short.push("events were lost".to_owned());
            }
            if observed.behind {
                short.push("the observer was behind".to_owned());
            }
            println!(
                "      observed by {} {}: {} processes made {} opens, {} of files that are the machine's own{}{}{}",
                observed.observer,
                observed.version,
                observed.processes,
                observed.opens,
                observed.outside.values().sum::<usize>(),
                match shown.is_empty() {
                    true => String::new(),
                    false => format!(
                        " ({}{})",
                        shown.join(", "),
                        if folders.len() > shown.len() { ", …" } else { "" }
                    ),
                },
                match &observed.system {
                    Some(system) => format!(
                        ", {} of the system's{}",
                        system.opens,
                        system
                            .build
                            .as_ref()
                            .map(|build| format!(" (build {build})"))
                            .unwrap_or_default()
                    ),
                    None => String::new(),
                },
                match short.is_empty() {
                    true => String::new(),
                    false => format!("; {}", short.join(", ")),
                }
            );
        }
        // Marked data in what its step left: which marker, where this machine wrote down
        // that it was planted, and where in the step's output it was.
        for seen in requirement
            .pass
            .iter()
            .flat_map(|pass| &pass.marks)
            .flat_map(|marks| &marks.seen)
        {
            let planted = provable_cli::marks::default_root()
                .and_then(|root| provable_cli::marks::planted(&root, &seen.marker))
                .map_or_else(
                    || "planted by nothing this machine wrote down".to_owned(),
                    |planted| format!("planted: {planted}"),
                );
            println!(
                "    marked data: marker {} was in its {}, line {} ({planted})",
                start(&seen.marker),
                seen.within,
                seen.line
            );
        }
    }
    // And of all of them: how much was looked through, so that none seen says something,
    // and how many passes' steps could not be looked at from here.
    let passes: Vec<_> = chain
        .requirements
        .iter()
        .filter_map(|requirement| requirement.pass.as_ref())
        .collect();
    if !passes.is_empty() {
        let scanned: Vec<_> = passes.iter().filter_map(|pass| pass.marks.as_ref()).collect();
        let (bytes, seen): (u64, usize) = scanned.iter().fold((0, 0), |(bytes, seen), marks| {
            (bytes + marks.bytes, seen + marks.seen.len())
        });
        println!(
            "  marked data: {} in what the {} steps scanned left ({bytes} bytes of logs, events and outputs){}",
            match seen {
                0 => "none".to_owned(),
                seen => format!("{seen} seen"),
            },
            scanned.len(),
            match passes.len() - scanned.len() {
                0 => String::new(),
                unscanned =>
                    format!("; {unscanned} passes say nothing of it (not read here, or made before steps were scanned)"),
            }
        );
    }
    if !passes.is_empty() {
        let watched = passes.iter().filter(|pass| pass.observed.is_some()).count();
        println!(
            "  observed: {watched} of the {} passes have a run of them again that an observer watched{}",
            passes.len(),
            if watched == 0 {
                " (prove --recheck --observe)"
            } else {
                ""
            }
        );
    }
    if let Some(channel) = &chain.channel {
        let reference = provable_cli::channel::reference(&chain.target);
        match &channel.at {
            Some(at) if channel.names == chain.commit => println!(
                "  {reference}: named this commit at {at}, {}",
                if channel.signed {
                    // The end of each key: every key of one algorithm begins the same.
                    let ends: Vec<String> = channel
                        .signed_by
                        .iter()
                        .filter_map(|key| key.split_once(' '))
                        .map(|(algorithm, key)| {
                            let end: String = key.chars().skip(key.chars().count().saturating_sub(12)).collect();
                            format!("{algorithm} …{end}")
                        })
                        .collect();
                    format!("signed as the target pins it, by {}", ends.join(" and "))
                } else {
                    "not signed by a key the target pins".to_owned()
                }
            ),
            Some(at) => println!(
                "  {reference}: at {at} it names {}, and no move of it named this commit",
                channel.names
            ),
            None => println!("  {reference}: never published in this repository"),
        }
    }
    for gap in gaps(chain) {
        println!("  does not hold: {gap}");
    }
    if whole { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

pub fn show_signal(state: &Path, runs: usize, json: bool) -> Done {
    let (signals, unread) = provable_cli::signal::runs(state, runs)?;
    let report = provable_cli::signal::json(state, &signals, &unread);
    say(json, &report, || vec![provable_cli::signal::said(&report)]);
    Ok(ExitCode::SUCCESS)
}

pub fn show_status(folders: &[PathBuf], cache: Option<PathBuf>, json: bool) -> ExitCode {
    use provable_cli::status::Level;
    let cache = cache.or_else(provable_cli::cache::CacheConfig::default_root);
    let now = provable_observe::now_ms();
    let deploy = deploy::default_root();
    let status = provable_cli::status::status_with(folders, cache.as_deref(), deploy.as_deref(), now);
    say(json, &status, || provable_cli::status::said(&status));
    match status.level {
        Level::Ok => ExitCode::SUCCESS,
        Level::Attention => ExitCode::from(NOT_NOW),
        Level::Failing => ExitCode::from(1),
    }
}

pub fn show_taken(input: &str, folders: &[PathBuf], json: bool) -> ExitCode {
    use provable_cli::take::{Stands, stands_said, taken, taken_json};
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
            eprintln!("{}", provable_cli::sample::first_line(&found));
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
pub fn only_target(state: &Path, channels: &[provable_cli::change::Published]) -> Result<String, String> {
    let judged = provable_records::files::names(&state.join("admissions"));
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
pub fn show_change(asked: ChangeAsked) -> Done {
    use provable_cli::brought::Fetched;
    use provable_cli::change::{Asked, Change, Published, State, board, change, moved, published, recent, said};
    let flake = &asked.flake;
    let named = format!("{}^{{commit}}", asked.commit);
    let whole = provable_cli::git::git(flake, &["rev-parse", "--verify", "--quiet", &named])
        .map_err(|_| format!("{:?} names no commit of {}", asked.commit, flake.display()))?;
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

pub fn converge(cache: Option<PathBuf>, machines: Vec<String>, hints: Vec<String>, wait: u64, json: bool) -> Done {
    use provable_cli::change::State;
    use provable_cli::converge;
    let options = converge::Options {
        cache: cache
            .or_else(provable_cli::cache::CacheConfig::default_root)
            .ok_or("this machine has no cache folder: say where with --cache")?,
        deploy: deploy::default_root(),
        machines,
        hints: match hints.is_empty() {
            true => told_to_look(),
            false => hints,
        },
        wait: std::time::Duration::from_secs(wait),
    };
    let found = converge::wait(&options, &mut |line| eprintln!("{line}"));
    say(json, &found, || converge::said(&found));
    Ok(match found.stands {
        State::Done => ExitCode::SUCCESS,
        State::Held => ExitCode::from(1),
        State::Waiting => ExitCode::from(NOT_NOW),
        State::Unread | State::NotSeen => ExitCode::from(2),
    })
}

pub fn show_evidence(options: &provable_cli::evidence::Options, lean: Option<PathBuf>, json: bool) -> Done {
    use provable_cli::evidence;
    let chain = evidence::gather(options)?;
    if let Some(file) = &lean {
        std::fs::write(file, evidence::lean(&chain)).map_err(|error| format!("{}: {error}", file.display()))?;
    }
    if !json {
        return Ok(say_evidence(&chain));
    }
    say(true, &evidence::json(&chain), Vec::new);
    Ok(zero_if(evidence::complete(&chain)))
}

pub fn show_due(options: &GateOptions) -> Done {
    use provable_cli::outstanding::{outstanding, passed, said};
    let outstanding = outstanding(&NixCli, options)?;
    for line in said(&options.target, &outstanding) {
        println!("{line}");
    }
    Ok(passed(&outstanding).map_or(ExitCode::from(2), zero_if))
}

pub fn show_attempt(flake: &Path, state: &Path, target: &str, name: Option<&str>, json: bool) -> Done {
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
