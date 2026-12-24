//! `deploy`: what a deployment did, said.

use crate::{Done, or_user, zero_if};
use provable_cli::asked::DeployRequest;
use provable_cli::deploy::{self, Ran, RunOptions as DeployRunOptions};
use provable_cli::{eprintln, print, println};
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

/// Call the deployment's verify command, say what it answered, and return whether the deployed
/// path is verified. `asked`: say also why nothing was verified. The agent's output is its log:
/// there only what changed.
pub fn verify_and_say(root: &Path, name: &str, agent: bool, asked: bool) -> Result<bool, String> {
    match deploy::verify(root, name, agent)? {
        deploy::Verified::Nothing(why) => {
            if asked && !agent {
                println!("provable deploy {name}: not verified: {why}");
            }
            Ok(false)
        }
        deploy::Verified::Attempted {
            outcome,
            exit,
            record,
            output,
            published,
        } => {
            use provable_cli::channel::VerifiedRef;
            let now = || provable_steps::timestamp(std::time::SystemTime::now());
            match &published {
                Some(Ok(VerifiedRef::Moved { reference, at, pushed })) => {
                    let pushed = pushed.as_ref().map(|r| format!(", pushed to {r}")).unwrap_or_default();
                    said(&format!(
                        "{} provable deploy {name}: verified: {reference} now names it ({at}), signed{pushed}\n",
                        now()
                    ));
                }
                Some(Ok(VerifiedRef::NotAfter { reference, names })) if !agent || record.is_some() => said(&format!(
                    "{} provable deploy {name}: verified: {reference} stays at {names}, which this commit is not after\n",
                    now()
                )),
                Some(Err(why)) => said(&format!(
                    "{} provable deploy {name}: verified, but not published: {why}\n",
                    now()
                )),
                _ => {}
            }
            if !agent || record.is_some() {
                said(&output);
                let code = exit.map_or("a signal".into(), |e| e.to_string());
                let record = record.map(|r| format!("; record {r}")).unwrap_or_default();
                said(&format!(
                    "{} provable deploy {name}: verify: {outcome:?} (exit {code}){record}\n",
                    provable_steps::timestamp(std::time::SystemTime::now())
                ));
            }
            Ok(outcome == deploy::Proof::Verified)
        }
    }
}

pub fn deploy(request: DeployRequest) -> Done {
    let root = deploy::default_root().ok_or("HOME is not set")?;
    let now = || provable_steps::timestamp(std::time::SystemTime::now());
    // What a channel offers is read first, and is then wanted as if it had been told.
    let request = match request {
        DeployRequest::WantOffered(mut wanted, from, store) => {
            let read = deploy::folder_of(&root, &wanted.name).and_then(|dir| provable_cli::offered::read(&dir, &from));
            let said = match &read {
                Ok(_) => None,
                Err(why) => Some(why.as_str()),
            };
            deploy::refused(&root, &wanted.name, said)?;
            match read {
                Err(why) => {
                    eprintln!("{} provable deploy {}: {why}", now(), wanted.name);
                    return Ok(ExitCode::from(1));
                }
                Ok(None) => {
                    println!(
                        "{} provable deploy {}: no {} in {} yet",
                        now(),
                        wanted.name,
                        provable_cli::channel::reference(&from.target),
                        from.url
                    );
                    return Ok(ExitCode::SUCCESS);
                }
                Ok(Some(offered)) => {
                    wanted.commit = offered.commit;
                    wanted.path = offered.path;
                    wanted.nar_hash = offered.nar_hash;
                    wanted.from = store.or(offered.binary_cache);
                    DeployRequest::Want(wanted)
                }
            }
        }
        // An undo says what is wanted instead, which is then put in place as any other.
        DeployRequest::Undo(name, by) => {
            let undone = deploy::undo(&root, &name, &or_user(by))?;
            println!(
                "{} provable deploy {name}: undone: back to {} ({}), the last that verified, until something other than {} is wanted",
                now(),
                undone.path,
                undone.commit,
                undone.instead_of
            );
            let by_hand = deploy::RunOptions {
                agent: false,
                force: false,
            };
            DeployRequest::Run(name, by_hand)
        }
        told => told,
    };
    match request {
        DeployRequest::WantOffered(..) | DeployRequest::Undo(..) => unreachable!("turned into another above"),
        DeployRequest::Want(wanted) => {
            if deploy::want(&root, &wanted)? {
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
        DeployRequest::Run(name, options) => match run_when_due(&root, &name, &options)? {
            Ran::NothingWanted => {
                if !options.agent {
                    println!("provable deploy {name}: nothing wanted yet");
                }
                Ok(ExitCode::SUCCESS)
            }
            Ran::AlreadyDeployed => {
                if !options.agent {
                    println!("provable deploy {name}: already deployed");
                }
                // Deployed is `run`'s answer; what the verify command says is told and recorded.
                verify_and_say(&root, &name, options.agent, false)?;
                Ok(ExitCode::SUCCESS)
            }
            Ran::Held(held, not) => {
                if !options.agent {
                    println!("provable deploy {name}: {}", deploy::said_held(&name, &held, &not));
                }
                Ok(ExitCode::SUCCESS)
            }
            Ran::Attempted {
                outcome,
                exit,
                record,
                output,
                held,
                authorized,
            } => {
                // The agent's output is its log: there only what changed, never every retry.
                if !options.agent || record.is_some() {
                    said(&output);
                    let code = exit.map_or("a signal".into(), |e| e.to_string());
                    let record = record.map(|r| format!("; record {r}")).unwrap_or_default();
                    let by = authorized
                        .map(|by| match by.confirmed_by {
                            Some(who) => format!(
                                "; acting on the blessing {} by {}, confirmed by {who}",
                                by.token, by.key
                            ),
                            None => format!("; acting on the approval {} by {}", by.token, by.key),
                        })
                        .unwrap_or_default();
                    said(&format!(
                        "{} provable deploy {name}: {outcome:?} (exit {code}){record}{by}\n",
                        now()
                    ));
                    if let Some(hold) = held {
                        said(&format!(
                            "{} provable deploy {name}: held, waiting for approval of {}: {}{}. To approve: provable deploy approve {name} --id {}\n",
                            now(),
                            hold.id,
                            hold.summary,
                            match (&hold.scope, hold.within_scope) {
                                (Some(scope), true) => format!(" (within the scope {scope})"),
                                (Some(scope), false) => format!(" (outside the scope {scope})"),
                                (None, _) => String::new(),
                            },
                            hold.id
                        ));
                    }
                }
                let deployed = outcome == deploy::Outcome::Deployed;
                if deployed {
                    verify_and_say(&root, &name, options.agent, false)?;
                }
                Ok(zero_if(deployed || options.agent))
            }
        },
        DeployRequest::Verify(name, agent) => Ok(zero_if(verify_and_say(&root, &name, agent, true)? || agent)),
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
                deploy::bless(&root, &name, &covers, seconds, &signing).map(|(file, until)| {
                    format!(
                        "blessed whatever its command says is within the scope {covers}, once confirmed, until {until}; approvals/{file}"
                    )
                })
            } else {
                deploy::approve(&root, &name, &covers, seconds, &signing).map(|(file, until, held)| {
                    format!(
                        "approved {covers} ({}) until {until}; approvals/{file}",
                        held.hold.summary
                    )
                })
            };
            println!("{} provable deploy {name}: {}", now(), made?);
            Ok(ExitCode::SUCCESS)
        }
        DeployRequest::Confirm { name, id, by } => {
            let by = or_user(by);
            let (file, held) = deploy::confirm(&root, &name, &id, &by)?;
            println!(
                "{} provable deploy {name}: {by} confirmed {id} ({}); confirmations/{file}",
                now(),
                held.hold.summary
            );
            Ok(ExitCode::SUCCESS)
        }
        DeployRequest::Revoke(name, by) => {
            let live = deploy::revoke(&root, &name, &or_user(by))?;
            println!(
                "{} provable deploy {name}: revoked: {live} approval(s) or blessing(s) were in force, and none is now",
                now()
            );
            Ok(ExitCode::SUCCESS)
        }
        DeployRequest::Status(name) => {
            let status = deploy::status(&root, &name)?;
            println!("{}", serde_json::to_string(&status).unwrap_or_default());
            Ok(zero_if(status.done))
        }
        DeployRequest::Wait(name, options) => {
            let status = match deploy::wait(&root, &name, &options)? {
                Ok(status) => status,
                Err(why) => {
                    eprintln!("provable deploy {name}: {why}");
                    return Ok(ExitCode::from(1));
                }
            };
            // The wanted commit is the one waited for; the path may have been put into place
            // for an earlier commit that offered the same path.
            match (&status.wanted, &status.deployed) {
                (Some(w), Some(d)) if w.commit == d.commit => {
                    println!("provable deploy {name}: deployed {}: wanted by {}", d.path, w.commit);
                }
                (Some(w), Some(d)) => println!(
                    "provable deploy {name}: deployed {}: wanted by {}, put into place for {}, which offered the same path",
                    d.path, w.commit, d.commit
                ),
                _ => unreachable!("done means wanted and deployed"),
            }
            if let Some(q) = status.verification.filter(|_| status.verified) {
                println!("provable deploy {name}: verified; see verifications/{}", q.record);
            }
            Ok(ExitCode::SUCCESS)
        }
    }
}
