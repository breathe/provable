//! `prove`, and what a run of checks or builds is said to have come to.

use super::collect::say_collection;
use crate::{Done, NOT_NOW, brief, interrupts, warn_if_stale, zero_if};
use provable_cli::build::LockOutcome;
use provable_cli::check::Options;
use provable_cli::nix::{Nix, NixCli};
use provable_cli::report::Report;
use provable_cli::{eprintln, println};
use provable_observation::slowed::newly_slowed;
use std::process::ExitCode;

/// Seconds as a person reads them: `3d 4h`, `5h 12m`, `40m`, `20s`.
pub fn short_duration(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (days, hours, minutes) = (seconds / 86_400, seconds % 86_400 / 3600, seconds % 3600 / 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, minutes) => format!("{minutes}m"),
        (0, hours, minutes) => format!("{hours}h {minutes}m"),
        (days, hours, _) => format!("{days}d {hours}h"),
    }
}

pub fn print(report: &Report, command: &str, what: &str) {
    let evaluated = report
        .evaluated
        .map(|seconds| format!(", evaluated in {seconds:.1}s"))
        .unwrap_or_default();
    // What the run was of, as it was taken at its start (docs/design.md, A run's subject).
    let of = report
        .subject
        .as_ref()
        .map(|subject| format!(" of {}", subject.said()))
        .unwrap_or_default();
    println!(
        "provable {command}: {} {what}{of} on {}, run {}{evaluated}",
        report.outcomes.len(),
        report.system,
        report.run
    );
    let width = report.outcomes.iter().map(|o| o.name.len()).max().unwrap_or(0);
    for outcome in &report.outcomes {
        let record = &outcome.record;
        // Told to be brief: a check that passed or was reused is counted below, not listed.
        if brief() && record.state.is_success() {
            continue;
        }
        let detail = match (&record.cause, record.output.get("reuse_summary")) {
            (Some(cause), _) => cause.summary.clone(),
            (None, Some(serde_json::Value::String(summary))) => summary.clone(),
            _ => String::new(),
        };
        println!(
            "  {:width$}  {:10} {:>7.1}s  {detail}",
            outcome.name,
            format!("{:?}", record.state),
            outcome.seconds
        );
        // A failed check shows the end of its log, so the reason is on the screen.
        if let Some(serde_json::Value::Array(lines)) = record.cause.as_ref().map(|c| &c.details["log_tail"]) {
            for line in lines.iter().rev().take(5).rev().filter_map(|l| l.as_str()) {
                println!("    | {line}");
            }
            let log = report.run_dir.join(format!("logs/{}.log", outcome.name));
            println!("    all of it: {}", log.display());
        }
    }
    if let [first, rest @ ..] = report.left_out.as_slice() {
        let more = match rest.len() {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        println!("left out, since Git does not track it: {first}{more}");
    }
    if brief() {
        let reused = report
            .outcomes
            .iter()
            .filter(|o| o.record.state == provable_steps::State::Reused)
            .count();
        let passed = report.outcomes.iter().filter(|o| o.record.state.is_success()).count();
        println!(
            "  {passed} passed ({reused} reused), {} did not{}",
            report.outcomes.len() - passed,
            report.ran_for().map(|why| format!("; {why}")).unwrap_or_default()
        );
    }
    // Reuse claims a check with a pass would pass again: how often that was tried, and held.
    if let Some((now, ever)) = &report.rechecked {
        println!(
            "rechecked: {} of this run's checks had a pass and ran again, {} failed under the same key, {} passed and made other outputs; in this state folder so far, {} failed and {} made other outputs of {}",
            now.rechecked,
            now.contradicted,
            now.outputs_differed,
            ever.contradicted,
            ever.outputs_differed,
            ever.rechecked
        );
    }
    // A key that moved only by files its last pass never read: the steps predicted to end
    // as that pass did, and how they ended. Said when this run had one.
    let predicted: Vec<provable_observation::reads::Tally> = report
        .outcomes
        .iter()
        .filter_map(|outcome| provable_observation::reads::of_step(&outcome.record))
        .collect();
    if !predicted.is_empty() {
        let ever = report
            .run_dir
            .parent()
            .and_then(std::path::Path::parent)
            .map(provable_observation::reads::tally)
            .unwrap_or_default();
        println!(
            "keys: {} of this run's checks ran for files their last pass never read ({:.1}s), {} ended otherwise; in this state folder's newest {} runs, {} such ({:.0}s), {} ended otherwise",
            predicted.len(),
            predicted.iter().map(|one| one.seconds).sum::<f64>(),
            predicted.iter().map(|one| one.ended_otherwise).sum::<usize>(),
            provable_observation::reads::TALLY_RUNS,
            ever.predicted,
            ever.seconds,
            ever.ended_otherwise
        );
    }
    // Said by the one run that shows it, and by `provable show costs` for as long as it holds.
    let ran = report.outcomes.iter().filter(|o| o.record.command_seconds().is_some());
    let ran = ran.map(|outcome| outcome.name.clone()).collect();
    let state = report.run_dir.parent().and_then(std::path::Path::parent);
    for slowed in state
        .map(|state| newly_slowed(state, &report.run, &ran))
        .unwrap_or_default()
    {
        println!("slower: {}", slowed.said());
    }
    // The commit's claims, judged again from what this run measured.
    match &report.claims {
        Some(Ok(judgement)) => {
            for claim in &judgement.judged {
                println!("claims: {}", claim.line());
            }
        }
        Some(Err(why)) => println!("claims: not judged again: {why}"),
        None => {}
    }
    println!("records: {}", report.run_dir.display());
}

/// End a command's output with what did not pass, by name: the end is what is read of a long
/// output, and a last line that says only where the records are reads as success.
pub fn say_short(report: &Report, command: &str) {
    if let Some(short) = report.short_of() {
        println!("provable {command}: did not pass: {short}");
    }
}

/// What a build did, said; its exit status.
pub fn say_built(built: &provable_cli::build::BuildReport, state: &std::path::Path) -> ExitCode {
    print(&built.report, "build", "entries");
    match &built.lock {
        LockOutcome::Written(name) => {
            println!("lock: {} (written)", state.join(name.as_str()).display())
        }
        LockOutcome::Confirmed(name) => {
            println!("lock: {} (already there)", state.join(name.as_str()).display())
        }
        LockOutcome::NotACommit { dirty_revision } => println!(
            "lock: none, the source has changes not committed ({})",
            dirty_revision.as_deref().unwrap_or("not a git repository")
        ),
        LockOutcome::Incomplete => println!("lock: none, not every entry was built and read back"),
        LockOutcome::Conflict(why) => println!("lock: refused, {why}"),
    }
    match &built.held {
        Some(Ok(dir)) => println!("held: the lock's outputs, by {}", dir.display()),
        Some(Err(why)) => println!("held: no, the lock's outputs could not be held: {why}"),
        None => {}
    }
    let lock_ok = !matches!(built.lock, LockOutcome::Conflict(_));
    say_short(&built.report, "prove --builds");
    if built.report.all_passed() && lock_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// Whether the flake asks that every run of its checks start a recheck behind itself
/// (`provable.recheckAfter`), asked of what the run was of: `subject`, or the folder as it
/// is when it is in no Git repository. Asked once the run has reported, so a flake that
/// cannot be asked is one that does not.
pub fn flake_rechecks(flake: &std::path::Path, subject: Option<&provable_steps::runs::Subject>) -> bool {
    let reference = match subject {
        Some(subject) => Ok(subject.reference.clone()),
        None => NixCli.resolve(flake).map(|resolved| resolved.reference),
    };
    reference
        .and_then(|reference| NixCli.homes(&reference))
        .map(|declared| declared.recheck_after)
        .unwrap_or(false)
}

/// `options`, for a recheck of what a run was of: the very commit it evaluated, a snapshot's
/// included, so edits since cannot change what is rechecked.
pub fn of_the_run(options: &Options, subject: Option<&provable_steps::runs::Subject>) -> Options {
    Options {
        of: match subject {
            Some(subject) => provable_cli::subject::Of::Rev(subject.commit.clone()),
            None => options.of.clone(),
        },
        ..options.clone()
    }
}

/// Start a recheck behind a run that took `ran`, and say so: the run does not wait for it.
pub fn recheck_behind(options: &Options, ran: std::time::Duration) {
    let budget = provable_cli::recheck::budget(ran);
    match provable_cli::recheck::start(options, budget) {
        Ok(process) => println!(
            "recheck: started behind this run (process {process}, up to {}s); it says what it does in {}",
            budget.as_secs(),
            options.state.join("recheck.log").display()
        ),
        Err(why) => eprintln!("provable: {why}"),
    }
}

pub fn prove(
    mut options: Options,
    target: Option<String>,
    then_recheck: bool,
    given: &provable_cli::inputs::Given,
) -> Done {
    warn_if_stale(&NixCli);
    let began = std::time::Instant::now();
    // A target's checks: the ones it requires of this machine's system, as `admit` runs, as
    // the run's subject declares them: taken once here, and the run is of it.
    let mut offered: Option<Vec<String>> = None;
    if let Some(target) = &target {
        let reference = match provable_cli::subject::take(&options.flake, &options.of)? {
            Some(subject) => {
                let reference = subject.reference.clone();
                options.of = provable_cli::subject::Of::Taken(Box::new(subject));
                reference
            }
            None => NixCli.resolve(&options.flake)?.reference,
        };
        let mut required = provable_cli::admit::required_checks(&NixCli, &reference, target)?;
        let none_of = |what: String| {
            println!(
                "provable prove: the target {target} requires {what} of {}",
                required.system
            );
            Ok(ExitCode::SUCCESS)
        };
        if required.checks.is_empty() {
            return none_of("no check".into());
        }
        if !options.only.is_empty() {
            required.checks.retain(|check| options.only.contains(check));
        }
        if required.checks.is_empty() {
            return none_of(format!("none of {}", options.only.join(", ")));
        }
        options.only = required.checks;
        offered = Some(required.offered);
    }
    options.interrupted = interrupts()?;
    let report = match &offered {
        Some(offered) => provable_cli::check::check_required(&NixCli, &options, offered, None),
        None if !given.is_empty() => provable_cli::check::check_given(&NixCli, &options, given),
        None => provable_cli::check::check(&NixCli, &options),
    }?;
    print(&report, "prove", "checks");
    // Asked for here, or by the flake for every run; a run that was itself a recheck has
    // done it. What is tried again is the commit's own passes, whatever the run was given.
    if !report.interrupted
        && !options.recheck
        && (then_recheck || (given.is_empty() && flake_rechecks(&options.flake, report.subject.as_ref())))
    {
        recheck_behind(&of_the_run(&options, report.subject.as_ref()), began.elapsed());
    }
    say_short(&report, "prove");
    Ok(match () {
        () if report.interrupted => ExitCode::from(130),
        () if report.all_passed() => ExitCode::SUCCESS,
        // Nothing failed, and not everything was observed.
        () if report.only_not_now() => ExitCode::from(NOT_NOW),
        () => ExitCode::from(1),
    })
}

pub fn prove_due(mut options: Options) -> Done {
    options.interrupted = interrupts()?;
    // The checks that are due, then a reading on a parent's code for a claim short of
    // them there, then the store's collection, as the scheduler runs them.
    let provable_cli::due::Looked {
        checks: looked,
        readings,
        collection,
    } = provable_cli::due::look(&NixCli, &options);
    for run in readings {
        let parent = provable_steps::short(&run.parent);
        match &run.ran {
            Ok(report) => println!(
                "provable prove --due: {} on the parent's code ({parent}) for a claim's readings: {}",
                run.check,
                report
                    .outcomes
                    .iter()
                    .map(|o| format!("{} {:?}", o.name, o.record.state))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Err(error) => {
                eprintln!(
                    "provable prove --due: {} could not run on the parent's code ({parent}): {error}",
                    run.check
                )
            }
        }
    }
    // What the collection came to fails nothing of the checks'.
    if let Some(collection) = collection {
        let _ = say_collection(collection, "prove --due");
    }
    // Each look publishes the machine's status, so what depends on the time (a
    // scheduled check overdue) is said as the time passes, by the machine's own clock.
    if matches!(looked, Ok(provable_cli::due::Due::Nothing(_))) {
        provable_cli::check::publish_status(&options.cache.root, &options.state);
    }
    match looked? {
        provable_cli::due::Due::Nothing(scheduled) => {
            let said: Vec<String> = scheduled
                .iter()
                .map(|(name, until)| format!("{name} in {}", short_duration(*until)))
                .collect();
            match said.is_empty() {
                true => println!("provable prove --due: no check runs of itself (`on.every`)"),
                false => println!("provable prove --due: nothing is due; next: {}", said.join(", ")),
            }
            Ok(ExitCode::SUCCESS)
        }
        provable_cli::due::Due::Ran(report) => {
            print(&report, "due", "checks");
            say_short(&report, "prove --due");
            Ok(match report.interrupted {
                true => ExitCode::from(130),
                // What could not observe now is due again at the next look, which is
                // what `due` is for: no failure.
                false => zero_if(report.all_passed() || report.only_not_now()),
            })
        }
    }
}

pub fn prove_recheck(mut options: Options, budget: std::time::Duration) -> Done {
    options.interrupted = interrupts()?;
    let done = provable_cli::recheck::run(&NixCli, &options, budget, &mut |report| {
        print(report, "prove", "checks")
    })?;
    match done.another {
        true => println!("provable prove --recheck: another recheck of this checkout is running"),
        false => println!(
            "provable prove --recheck: {} passes ran again in up to {}s, {} failed under the same key, {} passed and made other outputs; runs: {}",
            done.tally.rechecked,
            budget.as_secs(),
            done.tally.contradicted,
            done.tally.outputs_differed,
            done.runs.join(" ")
        ),
    }
    Ok(ExitCode::SUCCESS)
}
