//! `machine`: what a machine does for itself and for other machines.

use crate::{Done, NOT_NOW, zero_if};
use provable_cli::asked::{ServiceAsked, ServiceRequest};
use provable_cli::{eprintln, println};
use provable_effect::service::{Agent, Did, Hands, Launchctl, Restarted, remove, restart, restarting, stop};
use std::path::PathBuf;
use std::process::ExitCode;

pub fn hint_send(to: &[String]) -> ExitCode {
    let mut reached = true;
    for (machine, told) in provable_cli::hint::send(to) {
        match told {
            Ok(()) => println!("{machine} was told to look"),
            Err(why) => {
                reached = false;
                println!("{machine} could not be told to look: {why}");
            }
        }
    }
    zero_if(reached)
}

pub fn hint_drain() -> ExitCode {
    match provable_cli::hint::drain_standard_input() {
        0 => {}
        1 => println!("provable machine hint: told to look"),
        hints => println!("provable machine hint: told to look, {hints} times"),
    }
    ExitCode::SUCCESS
}

/// Nothing on standard output, which may be the turn's file; and whoever would read
/// standard error may be gone, which is no reason to stop.
pub fn service_return(name: &str, holding: bool) -> ExitCode {
    use std::io::Write as _;
    let mut said = std::io::stderr();
    match provable_effect::service::return_when_left(name, holding) {
        Ok(None) => ExitCode::SUCCESS,
        Ok(Some(settled)) => {
            let _ = writeln!(said, "provable machine service: {settled}");
            ExitCode::SUCCESS
        }
        Err(why) => {
            let _ = writeln!(said, "provable machine service: {why}");
            ExitCode::from(1)
        }
    }
}

/// What was done is among the step's events. What could not be stopped, or said there, is
/// this command's status.
pub fn command_stop(run: &std::path::Path, check: &str, job: Option<&str>) -> ExitCode {
    use std::io::Write as _;
    match provable_cli::command::stop_when_left(run, check, job) {
        Ok(gone) => zero_if(gone),
        Err(why) => {
            let _ = writeln!(std::io::stderr(), "provable machine command: {check}: {why}");
            ExitCode::from(1)
        }
    }
}

/// What a service's change is made with here.
fn with_hands<T>(change: impl FnOnce(&Hands) -> T) -> T {
    // The command to run while an agent is stopped: its own output is its own.
    let run = |command: &[String]| -> Result<(), String> {
        let status = std::process::Command::new(&command[0])
            .args(&command[1..])
            .status()
            .map_err(|error| format!("{} could not be started: {error}", command[0]))?;
        match status.success() {
            true => Ok(()),
            false => Err(format!("{} ended with {status}", command[0])),
        }
    };
    let end = |process: u32| {
        if let Some(process) = i32::try_from(process).ok().and_then(rustix::process::Pid::from_raw) {
            let _ = rustix::process::kill_process(process, rustix::process::Signal::TERM);
        }
    };
    change(&Hands {
        pause: &std::thread::sleep,
        run: &run,
        running: &provable_effect::service::running_as,
        end: &end,
    })
}

/// What a restart did, said.
fn said_restarted(did: &Restarted) -> String {
    let process = |pid: Option<u32>| pid.map_or("no process".to_owned(), |pid| format!("process {pid}"));
    let how = match did.did {
        Did::Left => return "left as it is: loaded, unchanged and not running".into(),
        Did::Replaced if did.was_loaded => "unloaded, replaced, loaded again",
        Did::Replaced => "installed and loaded",
        Did::Restarted => "restarted in place",
        _ => "found unloaded, loaded",
    };
    let outside = match did.outside.as_slice() {
        [] => String::new(),
        outside => format!(", after ending process {outside:?}, which ran it outside its agent"),
    };
    let took: Vec<String> = did
        .took
        .iter()
        .map(|(stage, long)| format!("{} {:.1}s", stage.said(), long.as_secs_f64()))
        .collect();
    format!(
        "{how}{outside}; it ran as {}, and now runs as {} ({})",
        process(did.before),
        process(did.now),
        took.join(", ")
    )
}

pub fn service(asked: ServiceAsked) -> Done {
    // A person's agents are loaded into their own session, and kept where launchd
    // looks for them.
    let own = |domain: Option<String>| domain.unwrap_or_else(|| format!("gui/{}", rustix::process::getuid().as_raw()));
    let kept = |installed: Option<PathBuf>, label: &str| {
        installed.unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                .join("Library/LaunchAgents")
                .join(format!("{label}.plist"))
        })
    };
    // One restart of a label at a time, unless whoever calls already holds its turn
    // (a check that borrowed the service, which stops and starts it through here).
    let ServiceAsked { request, holding } = asked;
    let name = match &request {
        ServiceRequest::Restart { label, .. }
        | ServiceRequest::Remove { label, .. }
        | ServiceRequest::Stop { label, .. } => label.clone(),
    };
    let _turn = provable_effect::service::turn(&name, holding, "provable machine service")?;
    let outcome = match request {
        ServiceRequest::Restart {
            label,
            plist,
            installed,
            domain,
            running,
            if_running,
            while_stopped,
            program,
            within,
        } => {
            let agent = Agent {
                installed: kept(installed, &label),
                domain: own(domain),
                label,
                plist,
                running,
                if_running,
                while_stopped,
                program,
                within,
            };
            let change = || with_hands(|hands| restart(&Launchctl, &agent, hands));
            let done = match holding {
                true => change(),
                false => restarting(&name, "provable machine service", change)?,
            };
            done.map(|did| said_restarted(&did))
        }
        ServiceRequest::Stop {
            domain,
            program,
            within,
            ..
        } => with_hands(|hands| stop(&Launchctl, &own(domain), &name, program.as_deref(), within, hands)).map(
            |outside| match outside.as_slice() {
                [] => "stopped".into(),
                outside => format!("stopped, and process {outside:?}, which ran it outside its agent, ended"),
            },
        ),
        ServiceRequest::Remove {
            installed,
            domain,
            within,
            ..
        } => {
            let installed = kept(installed, &name);
            remove(&Launchctl, &own(domain), &name, &installed, within, &std::thread::sleep).map(|there| match there {
                true => "unloaded, and its property list removed".into(),
                false => "nothing to take away: launchd did not have it, and no property list was there".into(),
            })
        }
    };
    match outcome {
        Ok(said) => {
            println!("provable machine service: {name}: {said}");
            Ok(ExitCode::SUCCESS)
        }
        Err(failed) => {
            eprintln!(
                "provable machine service: it failed to {}: {}",
                failed.stage.said(),
                failed.why
            );
            Ok(ExitCode::from(1))
        }
    }
}

pub fn machine_answer(proves: &provable_cli::answer::Proves) -> Done {
    use provable_cli::answer::Came;
    let say = |what: &str| {
        let now = provable_steps::timestamp(std::time::SystemTime::now());
        println!("{now} provable machine answer {}: {what}", proves.name);
    };
    // What a request came to is said to the gate that made it, and here: it is no failure of
    // this job.
    match provable_cli::answer::answer(proves, say)? {
        Came::Nothing | Came::Waits { .. } => {}
        Came::Proved(commit) => say(&format!("proved {commit}")),
        Came::Refused(why) => say(&why),
        Came::Later(why) => say(&format!("{why}; next time")),
    }
    Ok(ExitCode::SUCCESS)
}

pub fn machine_turn(asked: &provable_cli::turn::Asked, command: &[String]) -> Done {
    let turn = provable_cli::turn::turn_soon(
        asked,
        |asked, wait| {
            eprintln!(
                "provable machine turn: {} waits: {}",
                asked.name,
                provable_cli::turn::said(asked, wait)
            );
        },
        |seconds| {
            std::thread::sleep(std::time::Duration::from_secs(seconds));
            provable_observe::now_ms() as u64 / 1000
        },
    )?;
    // Not its turn, as was said: it asks again at its next interval.
    let Ok(turn) = turn else {
        return Ok(ExitCode::from(NOT_NOW));
    };
    let status = std::process::Command::new(&command[0]).args(&command[1..]).status();
    turn.end();
    let status = status.map_err(|error| format!("{}: {error}", command[0]))?;
    Ok(ExitCode::from(status.code().map_or(1, |code| code.clamp(0, 255) as u8)))
}
