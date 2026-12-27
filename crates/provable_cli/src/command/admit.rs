//! `admit`, `ask`, `take` and `gate`: judging commits, and what a judgement is said to be.

use super::prove::{flake_rechecks, print, recheck_behind, say_built};
use crate::{Done, brief, interrupts, this_program, warn_if_stale, zero_if};
use provable_cli::admit::{AdmitOptions, Step};
use provable_cli::asked::GateTurn;
use provable_cli::build::LockOutcome;
use provable_cli::channel::Published;
use provable_cli::check::Options;
use provable_cli::gate::{GateOptions, GateReport};
use provable_cli::nix::{Nix, NixCli};
use provable_cli::{eprintln, println};
use provable_judgement::Requirement;
use provable_records::Name;
use provable_steps::admission::Came;
use std::path::Path;
use std::process::ExitCode;

/// Ask for `checks`, or withdraw that they were asked for, and say what was done.
pub fn say_asked(options: &GateOptions, checks: &[String], withdraws: bool) -> Done {
    let target = &options.target;
    let of = match checks {
        [] => "all that other systems are to prove".to_owned(),
        checks => checks.join(", "),
    };
    let done = if withdraws {
        provable_cli::ask::withdraw(&NixCli, options, checks).map(|(commit, was)| match was {
            true => println!("withdrawn: {of}, of {commit} for {target}"),
            false => println!("nothing to withdraw: {of}, of {commit} for {target}, is not asked for here"),
        })
    } else {
        provable_cli::ask::ask(&NixCli, options, checks).map(|asked| {
            for (system, checks) in &asked.of {
                let what = if checks.is_empty() {
                    "its builds".to_owned()
                } else {
                    checks.join(", ")
                };
                println!(
                    "asked: a machine of {system} for {what}, of {} for {target}",
                    asked.commit
                );
            }
            println!("request: {}", asked.at);
            say_hinted(&provable_cli::hint::send(&options.hints), false);
            println!("where it stands: provable show due {target} --rev {}", asked.commit);
        })
    };
    done.map(|()| ExitCode::SUCCESS)
}

/// The gate's answer, said; its exit status.
pub fn say_gated(report: &GateReport, state: &Path) -> ExitCode {
    let admission = &report.admission;
    println!(
        "provable admit: {} at {}: {}",
        admission.target,
        admission.commit,
        if admission.admitted { "admitted" } else { "refused" }
    );
    say_requirements(report, state);
    let published = say_channel(report);
    say_waits(report);
    // An admission on a second answer says what the first was.
    for refusal in admission.refusals.iter().filter(|_| admission.admitted) {
        println!(
            "refused before: the machine of {} refused this commit at {}, and was asked again: {}",
            refusal.system, refusal.at, refusal.said
        );
    }
    say_passes(report);
    // Said at every gate, whatever it judged: where the pinned keys are on their way to
    // post-quantum ones, and the next step.
    for next in report.trust.iter().filter(|_| !brief()) {
        println!("trust: {next}");
    }
    say_claims(report);
    // Where the admitted commit landed, when the target says where one does.
    match &report.landed {
        None => {}
        Some(Ok(reference)) => println!("landed: {reference} names this commit"),
        Some(Err(why)) => println!("landed: not landed: {why}"),
    }
    let landed = !matches!(report.landed, Some(Err(_)));
    zero_if(admission.admitted && published && landed)
}

/// Each requirement and whether it is met, the lock of each system, and where the record is.
fn say_requirements(report: &GateReport, state: &Path) {
    let requirements = &report.admission.requirements;
    let named = |r: &Requirement| format!("{} {}/{}", r.kind, r.system, r.name);
    let width = requirements.iter().map(|r| named(r).len()).max().unwrap_or(0);
    for requirement in requirements.iter().filter(|r| !(brief() && r.met)) {
        let name = named(requirement);
        let state = if requirement.met { "met" } else { "not met" };
        let detail = requirement.evidence.as_deref().or(requirement.why.as_deref());
        println!("  {name:width$}  {state:7}  {}", detail.unwrap_or(""));
    }
    for (system, lock) in &report.locks {
        if brief() && !matches!(lock, LockOutcome::Conflict(_)) {
            continue;
        }
        let at = |name: &Name| state.join(name.as_str()).display().to_string();
        println!(
            "lock {system}: {}",
            match lock {
                LockOutcome::Written(name) => format!("{} (written)", at(name)),
                LockOutcome::Confirmed(name) => format!("{} (already there)", at(name)),
                LockOutcome::Conflict(why) => format!("refused, {why}"),
                _ => "none, not every declared entry is in the binary cache".to_owned(),
            }
        );
    }
    println!("record: {}", state.join(report.record.as_str()).display());
    if let Some(earlier) = &report.earlier {
        println!("tree: {}", earlier.said(&report.admission.target));
    }
}

/// What publishing did: the channel, what it holds in the binary cache, and the machines
/// told of it. Whether the channel is as it should be.
fn say_channel(report: &GateReport) -> bool {
    let to = |pushed: &Option<String>| {
        let to = pushed.as_ref().map(|remote| format!(", pushed to {remote}"));
        to.unwrap_or_default()
    };
    if let Some(why) = &report.no_channel {
        println!("channel: none published: {why}");
    }
    match &report.channel {
        None => {}
        Some(Ok(Published::Moved {
            reference,
            at,
            pushed,
            signed,
            cosigned,
            source,
            ..
        })) => {
            let signed = match (signed, cosigned) {
                (Some(_), Some(_)) => ", signed and co-signed",
                (Some(_), None) => ", signed",
                (None, Some(_)) => ", co-signed",
                (None, None) => "",
            };
            println!(
                "channel: {reference} now names this commit ({at}){signed}{}",
                to(pushed)
            );
            if let Some(source) = source {
                println!("channel: it gives the commit's own outputs, from its source at {source}");
            }
        }
        Some(Ok(Published::Unchanged { reference, pushed, .. })) => {
            println!("channel: {reference} already names this commit{}", to(pushed));
        }
        Some(Ok(Published::NotAfter { reference, names })) => {
            println!("channel: {reference} stays at {names}, which this commit is not after");
        }
        Some(Err(error)) => println!("channel: not published: {error}"),
    }
    // Said when it went well too, however little is asked for: nothing said would read the
    // same as a gate that never tried.
    if let Some(holds) = &report.holds {
        println!("holds: {}", holds.said());
    }
    if let Some(why) = &report.holds_unrecorded {
        println!("holds: not recorded: {why}");
    }
    say_hinted(&report.hinted, true);
    !matches!(report.channel, Some(Err(_)))
}

/// The machines told to look: those a hint did not reach, and, when `all`, those it did.
fn say_hinted(hinted: &[(String, Result<(), String>)], all: bool) {
    for (machine, told) in hinted {
        match told {
            Ok(()) if all => println!("hint: {machine} was told to look"),
            Ok(()) => {}
            Err(why) => {
                println!("hint: {machine} could not be told to look ({why}); it looks by itself on its interval")
            }
        }
    }
}

/// Each wait for another machine's part, and how it ended.
fn say_waits(report: &GateReport) {
    let admission = &report.admission;
    for waited in &report.waited {
        println!(
            "waited: {}s for a machine of {} to {}: {}{}",
            waited.seconds,
            waited.system,
            if waited.passes {
                "share a pass for each check of that system"
            } else {
                "build what the binary cache lacked"
            },
            match (waited.held, waited.passes) {
                (true, true) => "they are shared now",
                (false, true) => "some are still not shared",
                (true, false) => "it holds it now",
                (false, false) => "it still lacks it",
            },
            match &waited.asked {
                Ok(at) => format!(
                    " (asked by {} at {at})",
                    provable_cli::request::reference(&admission.target, &admission.commit)
                ),
                Err(why) => format!(" (no machine was asked: {why})"),
            }
        );
        match &waited.said {
            Some(said) if waited.other_keys || said.starts_with("a pass it shared") => {
                println!("waited: it ended there: {said}")
            }
            Some(said) => {
                println!("waited: it ended there, since that machine answered that it does not meet: {said}")
            }
            // No answer, and what was waited for did not come: whether a machine ever took
            // the request says which kind of silence that was.
            None if !waited.held && waited.passes => println!("waited: {}", waited.silence()),
            None => {}
        }
    }
}

/// This machine's answer for the gate that asked, and the passes that came from other
/// machines and went to them.
fn say_passes(report: &GateReport) {
    match &report.answered {
        None => {}
        Some(Ok(true)) => println!("answer: said what became of this machine's part, for the gate that asked"),
        Some(Ok(false)) => println!("answer: this machine had answered for this commit already"),
        Some(Err(why)) => println!("answer: not given: {why}"),
    }
    if report.taken > 0 {
        println!(
            "passes: {} read here were made on another machine, which shared them signed",
            report.taken
        );
    }
    match &report.shared {
        Some(Ok(shared)) if shared.written + shared.there > 0 => println!(
            "passes: of those this machine made, {} shared now in {} and {} there already{}",
            shared.written,
            shared.url,
            shared.there,
            match shared.rechecks {
                0 => String::new(),
                runs => format!("; and {runs} runs of them again, as this machine saw them end"),
            }
        ),
        Some(Ok(_)) | None => {}
        Some(Err(why)) => println!("passes: not shared: {why}"),
    }
}

/// What the commit claims, and what its records and its parent's say of each claim.
fn say_claims(report: &GateReport) {
    match &report.claims {
        None => {}
        Some(Ok(judgement)) => {
            for claim in &judgement.judged {
                println!("claims: {}", claim.line());
            }
        }
        Some(Err(why)) => println!("claims: not judged: {why}"),
    }
    match &report.unread_claim {
        Ok(None) => {}
        Ok(Some(said)) => println!("claims: warning: {said}"),
        Err(why) => println!("claims: the commit's message could not be read: {why}"),
    }
}

/// One turn of the repository's gate, each part by its own command and in this order: a
/// take may move the branch, which the admissions then judge. A part that could not be done
/// does not stop the rest: each says what it found, and the turn ends as the worst of them
/// did.
pub fn gate_turn(turn: &GateTurn) -> Done {
    let provable = this_program()?;
    let flake = turn.flake.display().to_string();
    let words = |words: &[&str]| words.iter().map(|word| (*word).to_owned()).collect::<Vec<String>>();
    let wait = turn.wait.map_or(vec![], |wait| words(&["--wait", &wait.to_string()]));
    let mut parts: Vec<Vec<String>> = vec![];
    for input in &turn.inputs {
        let mut part = words(&["take", "--brief", "--flake", &flake]);
        part.extend(words(&["--branch", &turn.branch, "--remote", &turn.remote]));
        part.extend(words(&["--channel", &input.channel, "--project", &input.project]));
        part.extend(wait.clone());
        for key in &input.signed_by {
            part.extend(words(&["--signed-by", key]));
        }
        part.extend(words(&[&input.name, &turn.target]));
        parts.push(part);
    }
    parts.push(words(&["prove", "--due", "--brief", "--flake", &flake]));
    let mut admit = words(&["admit", "--due", "--brief", "--flake", &flake]);
    admit.extend(words(&["--remote", &turn.remote, "--branch", &turn.branch]));
    admit.extend(wait);
    parts.push(admit);
    let mut worst = 0u8;
    for part in &parts {
        // 0: done, or nothing to do. 1: held or not admitted, which its records
        // say. Anything else: it could not be tried, which is said here.
        let ended = match std::process::Command::new(&provable).args(part).status() {
            Ok(status) => status.code().map_or(2, |code| code.clamp(0, 255) as u8),
            Err(error) => {
                eprintln!("provable gate: {}: {error}", provable.display());
                2
            }
        };
        if ended > 1 {
            // A take is named by its input, which is the word before its target.
            let named = match part[0].as_str() {
                "take" => format!("take {}", part[part.len() - 2]),
                _ => part[..2].join(" "),
            };
            eprintln!("provable gate: provable {named} could not be done (exit {ended})");
        }
        worst = worst.max(ended.min(2));
    }
    Ok(ExitCode::from(worst))
}

/// Say, for the gate that asked, that this machine took its request, or has it and waits.
pub fn say_taking(options: &GateOptions, waits: Option<String>, request: Option<&str>) -> Done {
    let (told, what) = match &waits {
        None => (
            provable_cli::answer::taking(&NixCli, options, request),
            "took the request",
        ),
        Some(on) => (
            provable_cli::answer::waiting(&NixCli, options, request, on),
            "has the request and waits for its turn",
        ),
    };
    match told.map_err(|why| format!("it could not be said that this machine {what}: {why}"))? {
        true => println!("provable admit: said that this machine {what}, for the gate that asked"),
        false => {
            println!("provable admit: nothing to say: it was said already, or the target names no one to sign it")
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Say what one step of an admission came to, as it ends.
pub fn say_step(step: Step, state: &Path) {
    match step {
        // Each admission says this in its own words.
        Step::OffLine { .. } => {}
        Step::Checked(report) => print(report, "prove", "checks"),
        Step::Built(built) => {
            let _ = say_built(built, state);
        }
        Step::Gated(report) => {
            let _ = say_gated(report, state);
        }
    }
}

/// Run what the repository says moves with an input, in its development shell, in the take's
/// checkout. `{commit}` in a word is the commit taken.
pub fn move_with_input(checkout: &Path, words: &[String], commit: &str) -> Result<(), String> {
    let output = std::process::Command::new(this_program()?)
        .args(["shell", "--flake"])
        .arg(checkout)
        .arg("--")
        .args(words.iter().map(|word| word.replace("{commit}", commit)))
        .current_dir(checkout)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("{}: {e}", words.join(" ")))?;
    if output.status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    let last: Vec<&str> = said.lines().rev().take(8).collect();
    Err(format!(
        "{}: {}",
        output.status,
        last.into_iter().rev().collect::<Vec<_>>().join(" | ")
    ))
}

pub fn take(taking: &provable_cli::take::TakeOptions, mut options: AdmitOptions) -> Done {
    use provable_cli::take::Took;
    use provable_steps::take::Came;
    warn_if_stale(&NixCli);
    options.interrupted = interrupts()?;
    // The commit that moves the lock is admitted as `provable admit` admits one, in the
    // checkout made for it, with this repository's records.
    let mut admit_there = |checkout: &Path, attempt: &str| {
        let there = AdmitOptions {
            flake: checkout.into(),
            of: Default::default(),
            ..options.clone()
        };
        let onto = provable_judgement::declared::Land {
            remote: taking.remote.clone(),
            branch: taking.branch.clone(),
        };
        let mut said = |step: Step| say_step(step, &options.state);
        provable_cli::attempt::admit(&NixCli, &there, Some(&onto), Some(attempt), &mut said)
    };
    let took = provable_cli::take::take(&NixCli, taking, &mut admit_there, &mut move_with_input);
    // The machine's status says how the take ended, and what it brought.
    provable_cli::check::publish_status(&options.cache.root, &taking.state);
    match took? {
        Took::NoChannel { url, reference } => {
            println!(
                "provable take: {url} has no {reference} yet; nothing to take for {}",
                taking.input
            );
            Ok(ExitCode::SUCCESS)
        }
        Took::NotYet { commit, fetches } => {
            println!(
                "provable take: the channel of {} admitted {commit}, and the input still fetches {fetches}: \
                         what it names has not moved yet; nothing taken, and it is looked at again",
                taking.input
            );
            Ok(ExitCode::SUCCESS)
        }
        Took::Current { commit } => {
            println!(
                "provable take: {} is at {commit}, the commit its channel admitted; nothing to take",
                taking.input
            );
            Ok(ExitCode::SUCCESS)
        }
        Took::Held(before) => {
            println!(
                "provable take: {} is held at {}: {} was tried at {} from this commit of {} ({}) and ended {}: {}. \
                         It is tried again when the channel names another commit or {} moves",
                taking.input,
                before.began.work.from,
                before.began.work.commit,
                before.began.began,
                before.began.work.branch,
                before.began.work.branch_at,
                before.ended.found.came.name(),
                before.ended.said,
                before.began.work.branch
            );
            Ok(ExitCode::from(1))
        }
        Took::Tried(record) => {
            println!(
                "provable take: {}: {}",
                record.ended.found.came.name(),
                record.ended.said
            );
            // What it brought, one commit that claims something to a line.
            for line in record.began.work.span.iter().flat_map(|span| span.said()) {
                println!("  {line}");
            }
            if let Some(why) = &record.began.work.span_unread {
                println!("  what it brings could not be read: {why}");
            }
            // The input's repository, where one here admitted the commit, is told.
            for told in provable_cli::told::tell_input(&options.cache.root, &taking.flake, &taking.channel, &record) {
                println!("  told: {}", told.display());
            }
            // And said where the repository's channel is published, for whoever
            // can read the repository: how it ended, in commits and check names.
            let said = provable_cli::gate::say_taken(
                &NixCli,
                &GateOptions {
                    flake: taking.flake.clone(),
                    state: taking.state.clone(),
                    target: options.target.clone(),
                    commit: None,
                    cache: options.binary_cache.clone(),
                    cache_root: options.cache.root.clone(),
                    wait: Default::default(),
                    wait_poll: Default::default(),
                    publish: false,
                    hints: vec![],
                },
                &provable_cli::taken::Took::from(&record),
            );
            match said {
                Ok(Some(said)) => println!(
                    "  said: {} ({}){}{}",
                    said.reference,
                    said.at,
                    if said.signed { ", signed" } else { "" },
                    said.pushed
                        .map(|remote| format!(", pushed to {remote}"))
                        .unwrap_or_default()
                ),
                Ok(None) => {}
                // What the take did stands; that it was not said is said.
                Err(why) => println!("  not said where its channel is published: {why}"),
            }
            Ok(zero_if(record.ended.found.came == Came::ADMITTED))
        }
    }
}

pub fn admit_due(looking: &provable_cli::landed::Options, mut options: AdmitOptions) -> Done {
    use provable_cli::landed::{Asks, Looked};
    warn_if_stale(&NixCli);
    options.interrupted = interrupts()?;
    let system = NixCli.system().unwrap_or_default();
    // Each target is admitted as `provable admit` admits one, in the checkout made
    // for the look, with this repository's records.
    let mut admit_there = |checkout: &Path, target: &str, asks: Asks| {
        let there = AdmitOptions {
            flake: checkout.into(),
            target: target.to_owned(),
            wait: match asks {
                Asks::Others => options.wait,
                Asks::Nobody => Some(std::time::Duration::ZERO),
            },
            of: Default::default(),
            ..options.clone()
        };
        // Whether what the gate found wanting is all another system's to make, and
        // was waited for and did not come: a machine of that system may yet make it,
        // with no new commit. What no machine could make (a build that reads the
        // flake's revision), or one answered that it could not, is not waited for,
        // and asking again would end the same.
        // Where nobody was asked or waited for now, it may come all the same.
        let mut elsewhere = false;
        let mut said = |step: Step| {
            match &step {
                Step::OffLine { off, .. } => eprintln!("provable admit --due: {target}: {}", off.said()),
                Step::Gated(report) => {
                    let unmet: Vec<_> = report.admission.requirements.iter().filter(|r| !r.met).collect();
                    let may_come = |on: &str| {
                        asks == Asks::Nobody
                            || report
                                .waited
                                .iter()
                                .any(|wait| wait.system == on && !wait.held && (wait.said.is_none() || wait.other_keys))
                    };
                    elsewhere = !unmet.is_empty() && unmet.iter().all(|r| r.system != system && may_come(&r.system));
                }
                Step::Checked(_) | Step::Built(_) => {}
            }
            say_step(step, &options.state);
        };
        let ended = provable_cli::attempt::admit(&NixCli, &there, None, None, &mut said)?;
        let again = match ended.found.came {
            Came::Error => return Err(ended.said),
            // Off its line until the branch or the channel moves, which a new look sees.
            Came::OffLine => false,
            Came::Admitted | Came::BuildsFailed | Came::ChecksFailed => false,
            Came::NotPublished | Came::Interrupted | Came::CutShort => true,
            Came::Refused => elsewhere,
        };
        Ok(provable_cli::landed::Judged {
            came: ended.found.came,
            again,
        })
    };
    let looked = provable_cli::landed::look(&NixCli, looking, &mut admit_there);
    provable_cli::check::publish_status(&options.cache.root, &options.state);
    let branch = format!("{} of {}", looking.branch, looking.remote);
    // What asks for nothing is said unless only what needs attention is.
    let quiet = |what: String| {
        if !brief() {
            println!("provable admit --due: {what}");
        }
        Ok(ExitCode::SUCCESS)
    };
    match looked? {
        Looked::Settled { commit } => quiet(format!(
            "{branch} names {commit}, which every target that judges it has judged"
        )),
        Looked::Waiting { commit, seconds } => quiet(format!(
            "{branch} names {commit}; what is not admitted there yet is asked again in {seconds}s"
        )),
        Looked::NoTarget { commit } => quiet(format!("no target of {commit} judges {branch} (on.branch)")),
        Looked::Admitted {
            commit,
            targets,
            earlier,
        } => {
            // One still waiting there is no failure of this look: it is the newer
            // commit that is asked for.
            for (commit, target, judged) in &earlier {
                let came = match judged {
                    Ok(judged) if judged.came == Came::Admitted => {
                        "admitted, on what was asked for before the branch moved on"
                    }
                    Ok(judged) if judged.again => "what was asked for is not there yet",
                    Ok(_) => "not admitted; its record says why",
                    Err(why) => why,
                };
                println!("provable admit --due: {target} at {commit} ({branch}, earlier): {came}");
            }
            let mut all = true;
            for (target, judged) in &targets {
                let came = match judged {
                    Ok(judged) if judged.came == Came::Admitted => "admitted".to_owned(),
                    Ok(judged) if judged.came == Came::OffLine => {
                        "not judged: it could not land, as said above".to_owned()
                    }
                    Ok(judged) if judged.again => "not admitted yet; asked again at the next look".to_owned(),
                    Ok(_) => "not admitted; its record says why".to_owned(),
                    Err(why) => format!("could not be judged: {why}"),
                };
                all = all && matches!(judged, Ok(judged) if judged.came == Came::Admitted);
                println!("provable admit --due: {target} at {commit} ({branch}): {came}");
            }
            Ok(zero_if(all))
        }
    }
}

pub fn admit(mut options: AdmitOptions, then_recheck: bool, attempt: Option<String>) -> Done {
    warn_if_stale(&NixCli);
    let began = std::time::Instant::now();
    // What is admitted, taken once, first: its checks, builds and judgement, and the
    // recheck behind it, are all of this commit (docs/design.md, A run's subject).
    let asked = match &options.of {
        provable_cli::subject::Of::Rev(rev) => rev.clone(),
        _ => "HEAD".to_owned(),
    };
    let subject =
        provable_cli::subject::take(&options.flake, &provable_cli::subject::Of::Rev(asked))?.ok_or_else(|| {
            format!(
                "{} is not in a Git repository, so it has no commit to admit",
                options.flake.display()
            )
        })?;
    // Said first as well as by the gate: until it lands, the message can be amended.
    if let Ok(Some(said)) = provable_cli::claims::unread_of(&options.flake, &subject.commit) {
        println!("claims: warning: {said}");
    }
    options.of = provable_cli::subject::Of::Rev(subject.commit.clone());
    options.interrupted = interrupts()?;
    // The target may ask for the recheck itself (`recheckAfter`).
    let asked = std::cell::Cell::new(then_recheck);
    // What the gate spent waiting for another machine is none of this run's work: the
    // recheck's time is a share of the work.
    let waited = std::cell::Cell::new(0u64);
    let mut said = |step: Step| {
        match &step {
            // The last line says it.
            Step::OffLine { ends: true, .. } => {}
            Step::OffLine { off, ends: false } => eprintln!(
                "provable admit: warning: {}, or the channel stays where it is",
                off.said()
            ),
            Step::Gated(report) => {
                asked.set(asked.get() || report.recheck_after);
                waited.set(report.waited.iter().map(|wait| wait.seconds).max().unwrap_or(0));
            }
            Step::Checked(_) | Step::Built(_) => {}
        }
        say_step(step, &options.state);
    };
    let ended = provable_cli::attempt::admit(&NixCli, &options, None, attempt.as_deref(), &mut said);
    // The machine's status says what the gate decided, after the checks' run said
    // what they found.
    provable_cli::check::publish_status(&options.cache.root, &options.state);
    if ended
        .as_ref()
        .is_ok_and(|ended| !matches!(ended.found.came, Came::OffLine | Came::Interrupted | Came::Error))
        && (asked.get() || flake_rechecks(&options.flake, Some(&subject)))
    {
        let checked = Options {
            flake: options.flake.clone(),
            state: options.state.clone(),
            only: vec![],
            cache: options.cache.clone(),
            interrupted: Default::default(),
            recheck: false,
            jobs: 1,
            select: Default::default(),
            of: provable_cli::subject::Of::Rev(subject.commit.clone()),
        };
        let worked = began
            .elapsed()
            .saturating_sub(std::time::Duration::from_secs(waited.get()));
        recheck_behind(&checked, worked);
    }
    let ended = ended?;
    match ended.found.came {
        Came::Admitted => Ok(ExitCode::SUCCESS),
        Came::Interrupted => Ok(ExitCode::from(130)),
        Came::Error => Err(ended.said),
        _ => {
            println!("provable admit: {}", ended.said);
            Ok(ExitCode::from(1))
        }
    }
}
