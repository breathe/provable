//! `root`: asking for a command to be run as root, and approving one.

use crate::{Done, or_user};
use provable_cli::asked::{RootAsked, RootRemote};
use provable_cli::{eprintln, println};
use std::process::ExitCode;

/// Pass `asked` to the root service on `host`: its `provable root submit`, the message on
/// its standard input.
pub fn root_remote(host: &str, asked: &provable_cli::root::Asked) -> Result<provable_cli::root::Answer, String> {
    use provable_cli::reach::{NOT_REACHED, command};
    let mut child = command(host, &["root".into(), "submit".into()])?
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("ssh {host}: {e}"))?;
    let written = child.stdin.take().map_or(Ok(()), |mut stdin| {
        use std::io::Write as _;
        writeln!(stdin, "{}", serde_json::to_string(asked).expect("JSON"))
    });
    let output = child.wait_with_output().map_err(|e| format!("ssh {host}: {e}"))?;
    // How it ended says more than a message it did not read.
    match output.status.code() {
        Some(0) => written.map_err(|e| format!("ssh {host}: {e}"))?,
        Some(NOT_REACHED) => {
            return Err(format!(
                "{host} was not reached, or the connection to it was lost before it answered. What it was \
                 asked may have been done: on {host}, `provable root status ID` says what became of a request"
            ));
        }
        _ => return Err(format!("ssh {host} provable root submit ended with {}", output.status)),
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("{host}'s root service answered: {e}"))
}

/// Say an answer of the root service's; and the exit code it means.
pub fn say_root(answer: &provable_cli::root::Answer) -> u8 {
    use provable_cli::root::Answer;
    match answer {
        Answer::Ran(ran) => {
            for line in &ran.tail {
                println!("  {line}");
            }
            match (ran.exit_code, &ran.error) {
                (_, Some(error)) => {
                    eprintln!("provable root: {} could not start: {error}", ran.request.said());
                    1
                }
                (Some(code), None) => {
                    println!(
                        "provable root: `{}` ran as root ({}), exit code {code}; log {}",
                        ran.request.said(),
                        ran.authorized_by,
                        ran.log
                    );
                    u8::try_from(code).unwrap_or(1)
                }
                (None, None) => {
                    println!(
                        "provable root: `{}` ended by a signal; log {}",
                        ran.request.said(),
                        ran.log
                    );
                    1
                }
            }
        }
        Answer::Refused(why) => {
            eprintln!("provable root: refused: {why}");
            1
        }
        other => {
            println!("{}", serde_json::to_string_pretty(other).expect("JSON"));
            0
        }
    }
}

pub fn run_root(asked: RootAsked) -> Done {
    use provable_cli::root::{Answer, Asked};
    match asked {
        RootAsked::Serve { config, state, socket } => {
            let config = provable_cli::root::Config::read(&config)?;
            if let Some(folder) = socket.parent() {
                std::fs::create_dir_all(folder).map_err(|error| format!("{}: {error}", folder.display()))?;
            }
            let service = std::sync::Arc::new(provable_cli::root::Service::new(config, state));
            provable_cli::root::serve(service, &socket)?;
            Ok(ExitCode::SUCCESS)
        }
        RootAsked::Ask { socket, by, command } => {
            let machine = match provable_cli::root::ask(&socket, &Asked::Declared)? {
                Answer::Declared(config) => config.machine,
                other => return Err(format!("the service answered {other:?}")),
            };
            let request = provable_cli::root::Request::new(&machine, &command, &or_user(by))?;
            let mut answer = provable_cli::root::ask(&socket, &Asked::Ask(request.clone()));
            let mut said = false;
            while let Ok(Answer::Waiting(id) | Answer::Running(id)) = &answer {
                if !said {
                    eprintln!(
                        "provable root: waiting for approval of `{}` ({id}): from the owner's machine, \
                         provable root approve {machine} {id}",
                        request.said()
                    );
                    said = true;
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
                answer = provable_cli::root::ask(&socket, &Asked::Status(request.id.clone()));
            }
            Ok(ExitCode::from(say_root(&answer?)))
        }
        RootAsked::Here { socket, asked } => Ok(ExitCode::from(say_root(&provable_cli::root::ask(&socket, &asked)?))),
        RootAsked::Submit { socket } => {
            let unread = |error: String| format!("the message on standard input: {error}");
            let mut line = String::new();
            std::io::stdin()
                .read_line(&mut line)
                .map_err(|error| unread(error.to_string()))?;
            let asked: Asked = serde_json::from_str(&line).map_err(|error| unread(error.to_string()))?;
            let answer = provable_cli::root::ask(&socket, &asked)?;
            println!("{}", serde_json::to_string(&answer).expect("JSON"));
            Ok(ExitCode::SUCCESS)
        }
        RootAsked::Remote {
            host,
            what,
            authority,
            routes,
        } => {
            // What waits there is left where this machine's status reads it, and a request
            // approved from here is taken out of it.
            let cache = provable_cli::cache::CacheConfig::default_root();
            let approving = match &what {
                RootRemote::Approve(id) => Some(id.clone()),
                _ => None,
            };
            let declared = || match root_remote(&host, &Asked::Declared)? {
                Answer::Declared(declared) => Ok(declared),
                other => Err(format!("{host} answered {other:?}")),
            };
            let signed = match what {
                RootRemote::Pending => Asked::Pending,
                RootRemote::Approve(id) => match root_remote(&host, &Asked::Show(id))? {
                    Answer::Request(request) => {
                        Asked::Approve(provable_cli::root::approval(&request, &authority, routes.as_deref())?)
                    }
                    other => return Err(format!("{host} answered {other:?}")),
                },
                RootRemote::Grant { scope, holder, seconds } => Asked::Grant(provable_cli::root::grant(
                    &declared()?,
                    &scope,
                    holder.as_deref(),
                    seconds,
                    &authority,
                    routes.as_deref(),
                )?),
                RootRemote::Revoke => Asked::Revoke(provable_cli::root::revocation(
                    &declared()?.machine,
                    &authority,
                    routes.as_deref(),
                )?),
            };
            let answer = root_remote(&host, &signed)?;
            if let Some(cache) = &cache {
                let changed = match (&answer, &approving) {
                    (Answer::Pending(requests), _) => provable_cli::root::publish_pending(cache, &host, requests)
                        .unwrap_or_else(|why| {
                            eprintln!("provable root: what waits on {host} was not left for status: {why}");
                            false
                        }),
                    (Answer::Ran(_), Some(id)) => provable_cli::root::forget_pending(cache, &host, id),
                    _ => false,
                };
                // The machine's published status says it when what waits changed, and only
                // then: what watches the file is not woken at each look.
                if changed && let Err(why) = provable_cli::status::publish(cache, cache) {
                    eprintln!("provable root: the machine's status was not published: {why}");
                }
            }
            Ok(ExitCode::from(say_root(&answer)))
        }
    }
}
