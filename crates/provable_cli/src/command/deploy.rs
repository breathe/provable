//! `deploy`: what a deployment did, said.

use crate::{Done, or_user, zero_if};
use provable_cli::asked::DeployRequest;
use provable_cli::deploy::{self, Ran, RunOptions as DeployRunOptions};
use provable_cli::{eprintln, offered, print, println};
use provable_effect::verified::VerifiedRef;
use provable_observation::observer::Asked;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The deployment's log, when what a run says goes there as well as to standard output: a
/// run by hand, or by a configuration's activation, of a deployment that has a log. The
/// agent's own standard output is that log already.
static DEPLOY_LOG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Say `text` of a deployment: to standard output, and to its log when this run is not the
/// agent's, so that the log holds every deployment whoever ran it.
pub fn said(text: &str) {
    use std::io::Write as _;
    print!("{text}");
    if let Some(log) = DEPLOY_LOG.get()
        && let Ok(mut file) = std::fs::File::options().create(true).append(true).open(log)
    {
        let _ = file.write_all(text.as_bytes());
    }
}

/// Run the deployment `name`: the agent once its next attempt is due, a run by hand at
/// once, with what it says going to the deployment's log as well.
pub fn run_when_due(root: &std::path::Path, name: &str, options: &DeployRunOptions) -> Result<Ran, String> {
    if options.agent {
        // The agent paces its own retries.
        deploy::await_retry(root, name, std::time::Duration::from_secs(2))?;
    } else if let Ok(status) = deploy::status(root, name)
        && let Some(log) = status.wanted.and_then(|wanted| wanted.log)
    {
        let _ = DEPLOY_LOG.set(PathBuf::from(log));
    }
    deploy::run(root, name, options)
}

/// Say `text` of the deployment `name` with the time, in its log as well: see [`said`].
fn said_now(name: &str, text: &str) {
    said(&format!("{} provable deploy {name}: {text}\n", now()));
}

fn now() -> String {
    provable_steps::timestamp(std::time::SystemTime::now())
}

/// How a command ended and where that is recorded, as a line about it ends.
fn ended_as(exit: Option<i32>, record: Option<String>) -> String {
    let code = exit.map_or("a signal".into(), |code| code.to_string());
    let record = record.map(|record| format!("; record {record}")).unwrap_or_default();
    format!("(exit {code}){record}")
}

/// Call the deployment's verify command, say what it answered, and return whether the deployed
/// path is verified. `asked`: say also why nothing was verified. The agent's output is its log:
/// there only what changed.
fn verify_and_say(root: &Path, name: &str, agent: bool, observer: Option<&Asked>, asked: bool) -> Result<bool, String> {
    let (outcome, exit, record, output, published) = match deploy::verify(root, name, agent, observer)? {
        deploy::Verified::Nothing(why) => {
            if asked && !agent {
                println!("provable deploy {name}: not verified: {why}");
            }
            return Ok(false);
        }
        deploy::Verified::Attempted {
            outcome,
            exit,
            record,
            output,
            published,
        } => (outcome, exit, record, output, published),
    };
    let tells = !agent || record.is_some();
    match &published {
        Some(Ok(VerifiedRef::Moved { reference, at, pushed })) => {
            let pushed = pushed.as_ref().map(|r| format!(", pushed to {r}")).unwrap_or_default();
            said_now(
                name,
                &format!("verified: {reference} now names it ({at}), signed{pushed}"),
            );
        }
        Some(Ok(VerifiedRef::NotAfter { reference, names })) if tells => said_now(
            name,
            &format!("verified: {reference} stays at {names}, which this commit is not after"),
        ),
        Some(Err(why)) => said_now(name, &format!("verified, but not published: {why}")),
        _ => {}
    }
    if tells {
        said(&output);
        said_now(name, &format!("verify: {outcome:?} {}", ended_as(exit, record)));
    }
    Ok(outcome == deploy::Proof::Verified)
}

pub fn deploy(request: DeployRequest) -> Done {
    let root = &deploy::default_root().ok_or("HOME is not set")?;
    match request {
        DeployRequest::Want(wanted) => want(root, &wanted),
        DeployRequest::WantOffered(wanted, from, store) => want_offered(root, wanted, &from, store),
        DeployRequest::Run(name, options) => run(root, &name, &options),
        DeployRequest::Undo(name, by, observer) => undo(root, &name, &or_user(by), observer),
        DeployRequest::Verify(name, agent, observer) => Ok(zero_if(
            verify_and_say(root, &name, agent, observer.as_ref(), true)? || agent,
        )),
        DeployRequest::Authorize {
            name,
            blessing,
            covers,
            seconds,
            authority,
            routes,
        } => {
            let signing = provable_cli::hold::Signing {
                authority: authority.as_deref(),
                routes: routes.as_deref(),
            };
            let made = if blessing {
                let (file, until) = deploy::bless(root, &name, &covers, seconds, &signing)?;
                format!(
                    "blessed whatever its command says is within the scope {covers}, once confirmed, until {until}; approvals/{file}"
                )
            } else {
                let (file, until, held) = deploy::approve(root, &name, &covers, seconds, &signing)?;
                format!(
                    "approved {covers} ({}) until {until}; approvals/{file}",
                    held.hold.summary
                )
            };
            println!("{} provable deploy {name}: {made}", now());
            Ok(ExitCode::SUCCESS)
        }
        DeployRequest::Confirm { name, id, by } => {
            let by = or_user(by);
            let (file, held) = deploy::confirm(root, &name, &id, &by)?;
            println!(
                "{} provable deploy {name}: {by} confirmed {id} ({}); confirmations/{file}",
                now(),
                held.hold.summary
            );
            Ok(ExitCode::SUCCESS)
        }
        DeployRequest::Revoke(name, by) => {
            let live = deploy::revoke(root, &name, &or_user(by))?;
            println!(
                "{} provable deploy {name}: revoked: {live} approval(s) or blessing(s) were in force, and none is now",
                now()
            );
            Ok(ExitCode::SUCCESS)
        }
        DeployRequest::Status(name) => {
            let status = deploy::status(root, &name)?;
            println!("{}", serde_json::to_string(&status).unwrap_or_default());
            Ok(zero_if(status.done))
        }
        DeployRequest::Wait(name, options) => wait(root, &name, &options),
    }
}

fn want(root: &Path, wanted: &deploy::Deployment) -> Done {
    if deploy::want(root, wanted)? {
        println!(
            "{} provable deploy {}: wants {} ({}); pending",
            now(),
            wanted.name,
            wanted.path,
            wanted.commit
        );
    }
    Ok(ExitCode::SUCCESS)
}

/// Read what a channel offers, and want that as if it had been told.
fn want_offered(root: &Path, mut wanted: deploy::Deployment, from: &offered::From, store: Option<String>) -> Done {
    let read = deploy::folder_of(root, &wanted.name).and_then(|dir| offered::read(&dir, from));
    deploy::refused(root, &wanted.name, read.as_ref().err().map(String::as_str))?;
    match read {
        Err(why) => {
            eprintln!("{} provable deploy {}: {why}", now(), wanted.name);
            Ok(ExitCode::from(1))
        }
        Ok(None) => {
            println!(
                "{} provable deploy {}: no {} in {} yet",
                now(),
                wanted.name,
                provable_observation::channel::reference(&from.target),
                from.url
            );
            Ok(ExitCode::SUCCESS)
        }
        Ok(Some(offered)) => {
            wanted.commit = offered.commit;
            wanted.path = offered.path;
            wanted.nar_hash = Some(offered.nar_hash);
            wanted.from = store.or(offered.binary_cache);
            want(root, &wanted)
        }
    }
}

/// Want the last path that verified instead, and put that in place as any other.
fn undo(root: &Path, name: &str, by: &str, observer: Option<Asked>) -> Done {
    let undone = deploy::undo(root, name, by)?;
    println!(
        "{} provable deploy {name}: undone: back to {} ({}), the last that verified, until something other than {} is wanted",
        now(),
        undone.path,
        undone.commit,
        undone.instead_of
    );
    let by_hand = DeployRunOptions {
        agent: false,
        force: false,
        observer,
    };
    run(root, name, &by_hand)
}

fn run(root: &Path, name: &str, options: &DeployRunOptions) -> Done {
    // The agent's output is its log: there only what changed, never every retry.
    let by_hand = |what: &str| {
        if !options.agent {
            println!("provable deploy {name}: {what}");
        }
    };
    match run_when_due(root, name, options)? {
        Ran::NothingWanted => by_hand("nothing wanted yet"),
        Ran::AlreadyDeployed => {
            by_hand("already deployed");
            // Deployed is `run`'s answer; what the verify command says is told and recorded.
            verify_and_say(root, name, options.agent, options.observer.as_ref(), false)?;
        }
        Ran::Held(held, not) => by_hand(&deploy::said_held(name, &held, &not)),
        Ran::Attempted {
            outcome,
            exit,
            record,
            output,
            held,
            authorized,
        } => {
            if !options.agent || record.is_some() {
                let by = authorized.map(|by| match by.confirmed_by {
                    Some(who) => format!(
                        "; acting on the blessing {} by {}, confirmed by {who}",
                        by.token, by.key
                    ),
                    None => format!("; acting on the approval {} by {}", by.token, by.key),
                });
                said(&output);
                let ended = ended_as(exit, record);
                said_now(name, &format!("{outcome:?} {ended}{}", by.unwrap_or_default()));
                if let Some(hold) = held {
                    let scope = match (&hold.scope, hold.within_scope) {
                        (Some(scope), true) => format!(" (within the scope {scope})"),
                        (Some(scope), false) => format!(" (outside the scope {scope})"),
                        (None, _) => String::new(),
                    };
                    let (id, summary) = (&hold.id, &hold.summary);
                    said_now(
                        name,
                        &format!(
                            "held, waiting for approval of {id}: {summary}{scope}. To approve: provable deploy approve {name} --id {id}"
                        ),
                    );
                }
            }
            let deployed = outcome == deploy::Outcome::Deployed;
            if deployed {
                verify_and_say(root, name, options.agent, options.observer.as_ref(), false)?;
            }
            return Ok(zero_if(deployed || options.agent));
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn wait(root: &Path, name: &str, options: &deploy::WaitOptions) -> Done {
    let status = match deploy::wait(root, name, options)? {
        Ok(status) => status,
        Err(why) => {
            eprintln!("provable deploy {name}: {why}");
            return Ok(ExitCode::from(1));
        }
    };
    // The wanted commit is the one waited for; the path may have been put into place for an
    // earlier commit that offered the same path.
    let (Some(wanted), Some(deployed)) = (&status.wanted, &status.deployed) else {
        unreachable!("done means wanted and deployed");
    };
    let earlier = match wanted.commit == deployed.commit {
        true => String::new(),
        false => format!(", put into place for {}, which offered the same path", deployed.commit),
    };
    println!(
        "provable deploy {name}: deployed {}: wanted by {}{earlier}",
        deployed.path, wanted.commit
    );
    if let Some(verification) = status.verification.filter(|_| status.verified) {
        println!(
            "provable deploy {name}: verified; see verifications/{}",
            verification.record
        );
    }
    Ok(ExitCode::SUCCESS)
}
