//! `provable`: the command. What was typed is read into a `Request` (asked.rs), and carried
//! out here with the library.

use provable_cli::admit::{AdmitOptions, Step};
use provable_cli::asked::{
    CollectedCache, DeployRequest, Request, RootAsked, RootRemote, ServiceAsked, ServiceRequest, USAGE, told_to_look,
};
use provable_cli::build::{LockOutcome, build};
use provable_cli::channel::Published;
use provable_cli::check::{Options, Report};
use provable_cli::deploy::{self, Ran, RunOptions as DeployRunOptions, machine_routes};
use provable_cli::gate::{GateOptions, gate};
use provable_cli::hook::{self, Format};
use provable_cli::nix::{Nix, NixCli};
use provable_cli::run::{SHELL_VARIABLE, prepare_run, session, shell_env, stale_shell, start, start_session, update};
use provable_steps::attempt::Came;
use std::path::PathBuf;
use std::process::ExitCode;

/// The exit status of `provable prove` when nothing failed but a check said it could not
/// observe now (`notNow`): sysexits' "try again later".
const NOT_NOW: u8 = 75;

fn fail(command: &str, why: impl std::fmt::Display) -> ExitCode {
    eprintln!("provable {command}: {why}");
    ExitCode::from(2)
}

/// Whether only what needs attention is said: what did not pass, what is not met, and the
/// judgement. Set once, from the command line.
static BRIEF: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn brief() -> bool {
    BRIEF.load(std::sync::atomic::Ordering::Relaxed)
}

/// Seal the secret on standard input into `out`, or make a hardware key and keep its handle
/// there, with the machine's helper: the one given, or the one its routes file names. What
/// to write in the routes file for it is printed.
fn authority(
    make_key: bool,
    algorithm: Option<&str>,
    presence: bool,
    helper: Option<PathBuf>,
    out: &std::path::Path,
) -> Result<(), String> {
    use std::io::Read;
    let program = match helper {
        Some(program) => program,
        None => machine_routes(None)?
            .helper
            .ok_or("no helper: give --helper PROGRAM, or name in PROVABLE_AUTHORITIES a routes file that has one")?,
    };
    let helper = provable_trust::hardware::Helper { program };
    let out = std::path::absolute(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let form = if make_key {
        let (handle, public) = match (algorithm, presence) {
            (Some(algorithm), true) => helper.make_key_asking(algorithm)?,
            (Some(algorithm), false) => helper.make_key_of(algorithm)?,
            (None, _) => helper.make_key()?,
        };
        provable_trust::hardware::keep(&out, handle.as_bytes())?;
        println!("{public}");
        "hardware"
    } else {
        let mut secret = vec![];
        std::io::stdin()
            .read_to_end(&mut secret)
            .map_err(|e| format!("the secret on standard input: {e}"))?;
        provable_trust::hardware::keep(&out, &helper.seal(&secret)?)?;
        "sealed"
    };
    println!("{}", serde_json::json!({ "form": form, "source": out }));
    Ok(())
}

/// Run `command` with the authority `name` as its only credentials for an S3-compatible
/// store, had for as long as the command runs; its exit status.
fn authority_with(name: &str, routes: Option<&str>, command: &[String]) -> Result<ExitCode, String> {
    let acquired = machine_routes(routes)?
        .acquire(name)
        .map_err(|refusal| refusal.to_string())?;
    let mut child = std::process::Command::new(&command[0]);
    child.args(&command[1..]);
    provable_trust::deliver(&mut child, Some(&acquired));
    let status = child.status().map_err(|e| format!("{}: {e}", command[0]))?;
    // Held until here: a sealed secret is there for the command and gone after it.
    drop(acquired);
    use std::os::unix::process::ExitStatusExt;
    let code = status.code().or(status.signal().map(|s| 128 + s)).unwrap_or(1);
    Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}

/// What this machine can act as, beside what the flake at `flake` asks for and what the steps
/// recorded under `state` used: printed, and nothing changed.
fn authority_audit(routes: Option<&str>, flake: &std::path::Path, state: Option<PathBuf>) -> Result<usize, String> {
    use provable_cli::audit::{Declared, Use, audit, last_uses};
    use provable_cli::nix::Nix;
    let routes = machine_routes(routes)?;
    let nix = provable_cli::nix::NixCli;
    let reference = nix.resolve(flake)?.reference;
    let mut declared = Declared::default();
    for (name, target) in nix.targets(&reference)? {
        let has_channel = target.has_channel();
        for (authority, by) in [
            (target.channel_authority, "channelAuthority"),
            (target.channel_cosigner, "channelCosigner"),
            (target.pass_authority, "passAuthority"),
        ] {
            if let Some(authority) = authority {
                declared.authorities.push(Use {
                    authority,
                    by: format!("provable.targets.{name}.{by}"),
                    algorithm: None,
                });
            }
        }
        let list = format!("provable.targets.{name}.channelKeys");
        // A target that publishes a channel and pins no key for it publishes it unsigned.
        if has_channel && target.channel_keys.is_empty() {
            declared.unpinned.push(list.clone());
        }
        declared
            .keys
            .extend(target.channel_keys.into_iter().map(|key| (list.clone(), key)));
        let list = format!("provable.targets.{name}.passKeys");
        declared
            .keys
            .extend(target.pass_keys.into_iter().map(|key| (list.clone(), key)));
    }
    if let Some(cache) = nix.builds(&reference, &nix.system()?)?.binary_cache {
        let uses = [
            (cache.read_authority, "readAuthority", None),
            (cache.write_authority, "writeAuthority", None),
            (
                cache.sign_authority,
                "signAuthority",
                Some("ed25519 (a Nix signing key)"),
            ),
        ];
        for (authority, by, algorithm) in uses {
            if let Some(authority) = authority {
                declared.authorities.push(Use {
                    authority,
                    by: format!("provable.binaryCache.{by}"),
                    algorithm: algorithm.map(str::to_owned),
                });
            }
        }
        let list = "provable.binaryCache.publicKeys".to_owned();
        declared
            .keys
            .extend(cache.public_keys.into_iter().map(|key| (list.clone(), key)));
    }
    let state = state.unwrap_or_else(|| flake.join(".provable"));
    let (mut uses, unread) = last_uses(&state);
    // A channel's signature is on the channel's own commit, not on a step: the newest commit
    // of each channel says whether its authority signed it, and when.
    for (name, target) in nix.targets(&reference)? {
        let Some(authority) = &target.channel_authority else {
            continue;
        };
        let Ok(public) = routes.public_key(authority) else {
            continue;
        };
        let Ok(Some((at, _))) = provable_cli::channel::current(flake, &name) else {
            continue;
        };
        if provable_cli::channel::signed_by(flake, &at, &[public]).unwrap_or(false) {
            let when = provable_cli::git::git(flake, &["log", "-1", "--format=%cI", &at]).unwrap_or_default();
            uses.insert(
                authority.clone(),
                (when, format!("{} at {at}", provable_cli::channel::reference(&name))),
            );
        }
    }
    let variables: Vec<String> = std::env::vars_os()
        .filter_map(|(name, _)| name.into_string().ok())
        .collect();
    let report = audit(&routes, &declared, &uses, &variables, &|authority| {
        routes.public_key(authority)
    });
    print!("{report}");
    if let Some(unread) = unread.said() {
        println!("last used, as far as the records could be read: {unread}");
    }
    Ok(report.replaceable.len())
}

/// Seconds as a person reads them: `3d 4h`, `5h 12m`, `40m`, `20s`.
fn short_duration(seconds: i64) -> String {
    let seconds = seconds.max(0);
    let (days, hours, minutes) = (seconds / 86_400, seconds % 86_400 / 3600, seconds % 3600 / 60);
    match (days, hours, minutes) {
        (0, 0, 0) => format!("{seconds}s"),
        (0, 0, minutes) => format!("{minutes}m"),
        (0, hours, minutes) => format!("{hours}h {minutes}m"),
        (days, hours, _) => format!("{days}d {hours}h"),
    }
}

fn print(report: &Report, command: &str, what: &str) {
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
    let predicted: Vec<provable_cli::reads::Tally> = report
        .outcomes
        .iter()
        .filter_map(|outcome| provable_cli::reads::of_step(&outcome.record))
        .collect();
    if !predicted.is_empty() {
        let ever = report
            .run_dir
            .parent()
            .and_then(std::path::Path::parent)
            .map(provable_cli::reads::tally)
            .unwrap_or_default();
        println!(
            "keys: {} of this run's checks ran for files their last pass never read ({:.1}s), {} ended otherwise; in this state folder's newest {} runs, {} such ({:.0}s), {} ended otherwise",
            predicted.len(),
            predicted.iter().map(|one| one.seconds).sum::<f64>(),
            predicted.iter().map(|one| one.ended_otherwise).sum::<usize>(),
            provable_cli::reads::TALLY_RUNS,
            ever.predicted,
            ever.seconds,
            ever.ended_otherwise
        );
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
fn say_short(report: &Report, command: &str) {
    if let Some(short) = report.short_of() {
        println!("provable {command}: did not pass: {short}");
    }
}

/// Warn, on standard error, when the session's shell is not the flake's current one.
fn warn_if_stale(nix: &dyn Nix) {
    let loaded = std::env::var(SHELL_VARIABLE).ok();
    if let Some(warning) = stale_shell(nix, loaded.as_deref()) {
        eprintln!("provable: warning: {warning}");
    }
}

/// Pass `asked` to the root service on `host`: `ssh HOST provable root submit`, the message
/// on its standard input.
fn root_remote(host: &str, asked: &provable_cli::root::Asked) -> Result<provable_cli::root::Answer, String> {
    let mut child = std::process::Command::new("ssh")
        .args([host, "provable", "root", "submit"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("ssh {host}: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write as _;
        writeln!(stdin, "{}", serde_json::to_string(asked).expect("JSON")).map_err(|e| format!("ssh {host}: {e}"))?;
    }
    let output = child.wait_with_output().map_err(|e| format!("ssh {host}: {e}"))?;
    if !output.status.success() {
        return Err(format!("ssh {host} provable root submit ended with {}", output.status));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("{host}'s root service answered: {e}"))
}

/// Say an answer of the root service's; and the exit code it means.
fn say_root(answer: &provable_cli::root::Answer) -> u8 {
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

fn run_root(asked: RootAsked) -> ExitCode {
    use provable_cli::root::{Answer, Asked};
    let failed = |why: String| fail("root", why);
    match asked {
        RootAsked::Serve { config, state, socket } => {
            let config = match provable_cli::root::Config::read(&config) {
                Ok(config) => config,
                Err(why) => return failed(why),
            };
            if let Some(folder) = socket.parent()
                && let Err(error) = std::fs::create_dir_all(folder)
            {
                return failed(format!("{}: {error}", folder.display()));
            }
            let service = std::sync::Arc::new(provable_cli::root::Service::new(config, state));
            match provable_cli::root::serve(service, &socket) {
                Ok(()) => ExitCode::SUCCESS,
                Err(why) => failed(why),
            }
        }
        RootAsked::Ask { socket, by, command } => {
            let machine = match provable_cli::root::ask(&socket, &Asked::Declared) {
                Ok(Answer::Declared(config)) => config.machine,
                Ok(other) => return failed(format!("the service answered {other:?}")),
                Err(why) => return failed(why),
            };
            let by = by
                .or_else(|| std::env::var("USER").ok())
                .unwrap_or_else(|| "someone".into());
            let request = match provable_cli::root::Request::new(&machine, &command, &by) {
                Ok(request) => request,
                Err(why) => return failed(why),
            };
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
            match answer {
                Ok(answer) => ExitCode::from(say_root(&answer)),
                Err(why) => failed(why),
            }
        }
        RootAsked::Here { socket, asked } => match provable_cli::root::ask(&socket, &asked) {
            Ok(answer) => ExitCode::from(say_root(&answer)),
            Err(why) => failed(why),
        },
        RootAsked::Submit { socket } => {
            let mut line = String::new();
            if let Err(error) = std::io::stdin().read_line(&mut line) {
                return failed(format!("the message on standard input: {error}"));
            }
            let asked: Asked = match serde_json::from_str(&line) {
                Ok(asked) => asked,
                Err(error) => return failed(format!("the message on standard input: {error}")),
            };
            match provable_cli::root::ask(&socket, &asked) {
                Ok(answer) => {
                    println!("{}", serde_json::to_string(&answer).expect("JSON"));
                    ExitCode::SUCCESS
                }
                Err(why) => failed(why),
            }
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
            let signed = (|| -> Result<Asked, String> {
                Ok(match what {
                    RootRemote::Pending => Asked::Pending,
                    RootRemote::Approve(id) => match root_remote(&host, &Asked::Show(id))? {
                        Answer::Request(request) => {
                            Asked::Approve(provable_cli::root::approval(&request, &authority, routes.as_deref())?)
                        }
                        other => return Err(format!("{host} answered {other:?}")),
                    },
                    RootRemote::Grant { scope, holder, seconds } => match root_remote(&host, &Asked::Declared)? {
                        Answer::Declared(declared) => Asked::Grant(provable_cli::root::grant(
                            &declared,
                            &scope,
                            holder.as_deref(),
                            seconds,
                            &authority,
                            routes.as_deref(),
                        )?),
                        other => return Err(format!("{host} answered {other:?}")),
                    },
                    RootRemote::Revoke => match root_remote(&host, &Asked::Declared)? {
                        Answer::Declared(declared) => Asked::Revoke(provable_cli::root::revocation(
                            &declared.machine,
                            &authority,
                            routes.as_deref(),
                        )?),
                        other => return Err(format!("{host} answered {other:?}")),
                    },
                })
            })();
            match signed.and_then(|asked| root_remote(&host, &asked)) {
                Ok(answer) => {
                    if let Some(cache) = &cache {
                        let changed = match (&answer, &approving) {
                            (Answer::Pending(requests), _) => {
                                provable_cli::root::publish_pending(cache, &host, requests).unwrap_or_else(|why| {
                                    eprintln!("provable root: what waits on {host} was not left for status: {why}");
                                    false
                                })
                            }
                            (Answer::Ran(_), Some(id)) => provable_cli::root::forget_pending(cache, &host, id),
                            _ => false,
                        };
                        // The machine's published status says it when what waits changed, and
                        // only then: what watches the file is not woken at each look.
                        if changed && let Err(why) = provable_cli::status::publish(cache, cache) {
                            eprintln!("provable root: the machine's status was not published: {why}");
                        }
                    }
                    ExitCode::from(say_root(&answer))
                }
                Err(why) => failed(why),
            }
        }
    }
}

/// Collect the binary cache `collected` when its collection is due (docs/design.md, What the
/// binary cache keeps), and say what it came to; its exit code: 0 when it collected, or
/// nothing was due, or nothing could be deleted yet; 1 when it failed.
fn collect_binary_cache(cache: &std::path::Path, collected: &CollectedCache) -> u8 {
    use provable_cli::holds;
    let now = std::time::SystemTime::now();
    let url = &collected.url;
    if !holds::due(cache, url, now) {
        println!("provable gc: {url}: no collection due: one ran less than a day ago");
        return 0;
    }
    let with = match &collected.authority {
        None => None,
        Some(name) => match machine_routes(collected.routes.as_deref())
            .and_then(|routes| routes.acquire(name).map_err(|refusal| refusal.to_string()))
        {
            Ok(with) => Some(with),
            Err(why) => {
                eprintln!("provable gc: {url}: not collected: the authority {name}: {why}");
                return 1;
            }
        },
    };
    let collection = provable_cli::objects::Objects::of(url)
        .and_then(|objects| holds::collect(cache, url, &objects, with.as_ref(), now));
    let gib = |bytes: u64| format!("{:.1} GiB", bytes as f64 / f64::from(1u32 << 30));
    match collection {
        Ok(c) => {
            let lapsed = c.holds.iter().filter(|held| held.lapsed).count();
            println!(
                "provable gc: {url}: {} holds files ({lapsed} lapsed) hold {} of its {} paths; {} younger than the grace are kept",
                c.holds.len(),
                c.held,
                c.paths,
                c.young
            );
            match (c.deleting, c.collectable) {
                (_, 0) => println!("provable gc: {url}: nothing to delete"),
                (true, n) => println!("provable gc: {url}: deleted {n} paths ({})", gib(c.collectable_bytes)),
                (false, n) => println!(
                    "provable gc: {url}: would delete {n} paths ({}), and deletes nothing until holds files have been seen for {} days{}",
                    gib(c.collectable_bytes),
                    holds::LAPSE.as_secs() / 86_400,
                    match &c.holds_since {
                        Some(since) => format!(" (since {since})"),
                        None => " (none has been seen)".into(),
                    }
                ),
            }
            for error in &c.errors {
                eprintln!("provable gc: {url}: {error}");
            }
            u8::from(!c.errors.is_empty())
        }
        Err(why) => {
            eprintln!("provable gc: {url}: not collected: {why}");
            1
        }
    }
}

/// Say what a look at the store came to (`provable machine gc`, and `provable prove --due` after its
/// checks), as `command`; and its exit code: 0 when it collected or nothing was due,
/// [`NOT_NOW`] when runs held the store, 1 when it failed.
fn say_collection(looked: Result<provable_cli::collect::Looked, String>, command: &str) -> u8 {
    use provable_cli::collect::{Due, Looked};
    let gib = |bytes: Option<u64>| {
        bytes
            .map(|bytes| format!("{:.1} GiB", bytes as f64 / f64::from(1u32 << 30)))
            .unwrap_or_else(|| "?".into())
    };
    match looked {
        Ok(Looked::NotDue { last }) => {
            println!(
                "provable {command}: no garbage collection due: nothing let go since the last, which ended {last}"
            );
            0
        }
        Ok(Looked::NotNow { due, held_by }) => {
            let why = match due {
                Due::First => "none has run here".to_owned(),
                Due::Released { releases, since } => format!("{releases} releases since {since}"),
                Due::Not { .. } => "asked".to_owned(),
            };
            println!(
                "provable {command}: garbage collection due ({why}), not now: runs hold the store ({})",
                held_by.join("; ")
            );
            NOT_NOW
        }
        Ok(Looked::Collected(collection)) => match &collection.error {
            None => {
                println!(
                    "provable {command}: collected the store ({}) in {:.1}s: {}; free {} -> {}",
                    collection.why,
                    collection.seconds,
                    collection.said,
                    gib(collection.free_before),
                    gib(collection.free_after),
                );
                0
            }
            Some(error) => {
                eprintln!("provable {command}: garbage collection failed: {error}");
                1
            }
        },
        Err(error) => {
            eprintln!("provable {command}: the store was not looked at: {error}");
            1
        }
    }
}

/// What a build did, said; its exit status.
fn say_built(built: &provable_cli::build::BuildReport, state: &std::path::Path) -> ExitCode {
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
fn flake_rechecks(flake: &std::path::Path, subject: Option<&provable_steps::runs::Subject>) -> bool {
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
fn of_the_run(options: &Options, subject: Option<&provable_steps::runs::Subject>) -> Options {
    Options {
        of: match subject {
            Some(subject) => provable_cli::subject::Of::Rev(subject.commit.clone()),
            None => options.of.clone(),
        },
        ..options.clone()
    }
}

/// Start a recheck behind a run that took `ran`, and say so: the run does not wait for it.
fn recheck_behind(options: &Options, ran: std::time::Duration) {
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

/// The chain behind a commit, link by link; its exit status.
fn say_evidence(chain: &provable_cli::evidence::Chain) -> ExitCode {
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

/// Ask for `checks`, or withdraw that they were asked for, and say what was done.
fn say_asked(options: &GateOptions, checks: &[String], withdraws: bool) -> ExitCode {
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
            for (machine, told) in provable_cli::hint::send(&options.hints) {
                if let Err(why) = told {
                    println!("hint: {machine} could not be told to look ({why}); it looks by itself on its interval");
                }
            }
            println!("where it stands: provable show due {target} --rev {}", asked.commit);
        })
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => fail("ask", why),
    }
}

/// The gate's answer, said; its exit status.
fn say_gated(report: &provable_cli::gate::GateReport, state: &std::path::Path) -> ExitCode {
    let admission = &report.admission;
    println!(
        "provable admit: {} at {}: {}",
        admission.target,
        admission.commit,
        if admission.admitted { "admitted" } else { "refused" }
    );
    let width = admission
        .requirements
        .iter()
        .map(|r| r.kind.len() + r.system.len() + r.name.len() + 2)
        .max()
        .unwrap_or(0);
    for requirement in &admission.requirements {
        if brief() && requirement.met {
            continue;
        }
        let name = format!("{} {}/{}", requirement.kind, requirement.system, requirement.name);
        let state = if requirement.met { "met" } else { "not met" };
        let detail = requirement
            .evidence
            .as_deref()
            .or(requirement.why.as_deref())
            .unwrap_or("");
        println!("  {name:width$}  {state:7}  {detail}");
    }
    for (system, lock) in &report.locks {
        if brief() && !matches!(lock, LockOutcome::Conflict(_)) {
            continue;
        }
        match lock {
            LockOutcome::Written(name) => {
                println!("lock {system}: {} (written)", state.join(name.as_str()).display())
            }
            LockOutcome::Confirmed(name) => {
                println!("lock {system}: {} (already there)", state.join(name.as_str()).display())
            }
            LockOutcome::Conflict(why) => println!("lock {system}: refused, {why}"),
            _ => println!("lock {system}: none, not every declared entry is in the binary cache"),
        }
    }
    println!("record: {}", state.join(report.record.as_str()).display());
    if let Some(earlier) = &report.earlier {
        println!("tree: {}", earlier.said(&report.admission.target));
    }
    let to = |pushed: &Option<String>| match pushed {
        Some(remote) => format!(", pushed to {remote}"),
        None => String::new(),
    };
    if let Some(why) = &report.no_channel {
        println!("channel: none published: {why}");
    }
    let published = match &report.channel {
        None => true,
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
            true
        }
        Some(Ok(Published::Unchanged { reference, pushed, .. })) => {
            println!("channel: {reference} already names this commit{}", to(pushed));
            true
        }
        Some(Ok(Published::NotAfter { reference, names })) => {
            println!("channel: {reference} stays at {names}, which this commit is not after");
            true
        }
        Some(Err(error)) => {
            println!("channel: not published: {error}");
            false
        }
    };
    // Said when it went well too, however little is asked for: nothing said would read the
    // same as a gate that never tried.
    if let Some(holds) = &report.holds {
        println!("holds: {}", holds.said());
    }
    if let Some(why) = &report.holds_unrecorded {
        println!("holds: not recorded: {why}");
    }
    for (machine, told) in &report.hinted {
        match told {
            Ok(()) => println!("hint: {machine} was told to look"),
            Err(why) => {
                println!("hint: {machine} could not be told to look ({why}); it looks by itself on its interval")
            }
        }
    }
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
                    provable_cli::channel::request_reference(&report.admission.target, &report.admission.commit)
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
    // An admission on a second answer says what the first was.
    for refusal in admission.refusals.iter().filter(|_| admission.admitted) {
        println!(
            "refused before: the machine of {} refused this commit at {}, and was asked again: {}",
            refusal.system, refusal.at, refusal.said
        );
    }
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
    // Said at every gate, whatever it judged: where the pinned keys are on their way to
    // post-quantum ones, and the next step.
    for next in report.trust.iter().filter(|_| !brief()) {
        println!("trust: {next}");
    }
    // What the commit claims, and what its records and its parent's say of each claim.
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
    // Where the admitted commit landed, when the target says where one does.
    let landed = match &report.landed {
        None => true,
        Some(Ok(reference)) => {
            println!("landed: {reference} names this commit");
            true
        }
        Some(Err(why)) => {
            println!("landed: not landed: {why}");
            false
        }
    };
    if admission.admitted && published && landed {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn main() -> ExitCode {
    // What else collects this machine's store is said by its own files, read from here.
    let _ = provable_cli::status::SYSTEM_ROOT.set(PathBuf::from("/"));
    let typed: Vec<String> = std::env::args().skip(1).collect();
    if let Some(help) = provable_cli::help::asked(&typed, USAGE) {
        println!("{help}");
        return ExitCode::SUCCESS;
    }
    let request = match provable_cli::asked::read(typed.clone()) {
        Ok((request, brief)) => {
            BRIEF.store(brief, std::sync::atomic::Ordering::Relaxed);
            request
        }
        Err(why) => {
            // As much of the usage text as bears on what was typed.
            let usage = provable_cli::help::refused(&typed, USAGE);
            eprintln!("{why}{}{usage}", if why.is_empty() { "" } else { "\n" });
            return ExitCode::from(2);
        }
    };
    // The kind of run this is, for a run's own record of itself, where the first word typed
    // does not say it.
    match &request {
        Request::Due(..) => provable_cli::sample::made_by("due"),
        Request::Recheck(..) => provable_cli::sample::made_by("recheck"),
        Request::Build(..) => provable_cli::sample::made_by("build"),
        Request::Judge(..) | Request::Taking(..) => provable_cli::sample::made_by("judge"),
        _ => {}
    }
    match request {
        Request::Deploy(request) => deploy_main(request),
        Request::Signal { state, runs, json } => match provable_cli::signal::runs(&state, runs) {
            Ok((signals, unread)) => {
                let report = provable_cli::signal::json(&state, &signals, &unread);
                match json {
                    true => println!("{}", serde_json::to_string_pretty(&report).expect("JSON")),
                    false => println!("{}", provable_cli::signal::said(&report)),
                }
                ExitCode::SUCCESS
            }
            Err(why) => fail("show signal", why),
        },
        Request::GuideDocs => {
            println!("{}", provable_cli::help::guide_docs());
            ExitCode::SUCCESS
        }
        Request::Status { folders, cache, json } => {
            use provable_cli::status::Level;
            let cache = cache.or_else(provable_cli::cache::CacheConfig::default_root);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|since| since.as_millis() as i64)
                .unwrap_or(0);
            let deploy = provable_cli::deploy::default_root();
            let status = provable_cli::status::status_with(&folders, cache.as_deref(), deploy.as_deref(), now);
            match json {
                true => println!("{}", serde_json::to_string_pretty(&status).expect("JSON")),
                false => provable_cli::status::said(&status)
                    .iter()
                    .for_each(|line| println!("{line}")),
            }
            match status.level {
                Level::Ok => ExitCode::SUCCESS,
                Level::Attention => ExitCode::from(NOT_NOW),
                Level::Failing => ExitCode::from(1),
            }
        }
        Request::Taken { input, folders, json } => {
            use provable_cli::take::Stands;
            let (newest, stands) = provable_cli::take::taken(&input, &folders);
            if json {
                let said = provable_cli::take::taken_json(&input, newest.as_deref(), &stands);
                println!("{}", serde_json::to_string_pretty(&said).expect("JSON"));
            } else {
                match &newest {
                    Some(commit) => {
                        println!("provable show taken: the newest commit of {input} a take here is of is {commit}")
                    }
                    None => println!("provable show taken: no take of {input} is recorded here"),
                }
                for (folder, stands) in &stands {
                    println!("  {}", provable_cli::take::stands_said(folder, stands));
                }
            }
            match stands.iter().all(|(_, stands)| matches!(stands, Stands::At(_))) {
                true => ExitCode::SUCCESS,
                false => ExitCode::from(1),
            }
        }
        Request::SampleReport { state, check, run } => {
            match provable_cli::sample::report(&state, &check, run.as_deref()) {
                Ok(found) => {
                    eprintln!("{}", provable_cli::sample::first_line(&found));
                    println!("{}", serde_json::to_string_pretty(&found).expect("JSON"));
                    ExitCode::SUCCESS
                }
                Err(why) => {
                    eprintln!("provable sample: {why}");
                    ExitCode::FAILURE
                }
            }
        }
        Request::SampleThere { machine, words } => {
            use provable_cli::reach::{NOT_REACHED, command};
            let ended = command(&machine, &words)
                .and_then(|mut command| command.status().map_err(|error| format!("ssh {machine}: {error}")));
            match ended.map(|status| status.code()) {
                // What it printed is that machine's answer, and so is how it ended.
                Ok(Some(code)) if code != NOT_REACHED => ExitCode::from(u8::try_from(code).unwrap_or(1)),
                Ok(_) => {
                    eprintln!(
                        "provable sample: {machine} was not reached, or was lost before it answered: this says nothing of the run"
                    );
                    ExitCode::from(NOT_REACHED as u8)
                }
                Err(why) => {
                    eprintln!("provable sample: {machine} could not be asked: {why}");
                    ExitCode::from(NOT_REACHED as u8)
                }
            }
        }
        Request::Sample(asked) => match provable_cli::sample::sample(&asked) {
            Ok(found) => {
                eprintln!("{}", provable_cli::sample::first_line(&found));
                println!("{}", serde_json::to_string_pretty(&found).expect("JSON"));
                ExitCode::SUCCESS
            }
            Err(why) => {
                eprintln!("provable sample: {why}");
                ExitCode::FAILURE
            }
        },
        Request::HintSend(to) => {
            let mut reached = true;
            for (machine, told) in provable_cli::hint::send(&to) {
                match told {
                    Ok(()) => println!("{machine} was told to look"),
                    Err(why) => {
                        reached = false;
                        println!("{machine} could not be told to look: {why}");
                    }
                }
            }
            if reached { ExitCode::SUCCESS } else { ExitCode::from(1) }
        }
        // Nothing on standard output, which may be the turn's file; and whoever would read
        // standard error may be gone, which is no reason to stop.
        Request::ServiceReturn { name, holding } => {
            use std::io::Write as _;
            let mut said = std::io::stderr();
            match provable_effect::service::return_when_left(&name, holding) {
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
        Request::Service(request) => {
            use provable_effect::service::{Agent, Did, Hands, Launchctl, remove, restart, restarting};
            // A person's agents are loaded into their own session, and kept where launchd
            // looks for them.
            let own = |domain: Option<String>| {
                domain.unwrap_or_else(|| format!("gui/{}", rustix::process::getuid().as_raw()))
            };
            let kept = |installed: Option<PathBuf>, label: &str| {
                installed.unwrap_or_else(|| {
                    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
                        .join("Library/LaunchAgents")
                        .join(format!("{label}.plist"))
                })
            };
            let pause = |long: std::time::Duration| std::thread::sleep(long);
            // The command to run while an agent is stopped: its own output is its own.
            let run = |command: &[String]| -> Result<(), String> {
                let status = std::process::Command::new(&command[0])
                    .args(&command[1..])
                    .status()
                    .map_err(|error| format!("{} could not be started: {error}", command[0]))?;
                if status.success() {
                    Ok(())
                } else {
                    Err(format!("{} ended with {status}", command[0]))
                }
            };
            let process = |pid: Option<u32>| pid.map_or("no process".to_owned(), |pid| format!("process {pid}"));
            let end = |process: u32| {
                if let Some(process) = i32::try_from(process).ok().and_then(rustix::process::Pid::from_raw) {
                    let _ = rustix::process::kill_process(process, rustix::process::Signal::TERM);
                }
            };
            let hands = Hands {
                pause: &pause,
                run: &run,
                running: &provable_effect::service::running_as,
                end: &end,
            };
            // One restart of a label at a time, unless whoever calls already holds its turn
            // (a check that borrowed the service, which stops and starts it through here).
            let ServiceAsked { request, holding } = request;
            let name = match &request {
                ServiceRequest::Restart { label, .. }
                | ServiceRequest::Remove { label, .. }
                | ServiceRequest::Stop { label, .. } => label.clone(),
            };
            let _turn = match provable_effect::service::turn(&name, holding, "provable machine service") {
                Ok(turn) => turn,
                Err(why) => return fail("machine service", why),
            };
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
                        label: label.clone(),
                        plist,
                        running,
                        if_running,
                        while_stopped,
                        program,
                        within,
                    };
                    let change = || restart(&Launchctl, &agent, &hands);
                    let done = match holding {
                        true => change(),
                        false => match restarting(&label, "provable machine service", change) {
                            Ok(done) => done,
                            Err(why) => return fail("machine service", why),
                        },
                    };
                    done.map(|did| {
                        let took: Vec<String> = did
                            .took
                            .iter()
                            .map(|(stage, long)| format!("{} {:.1}s", stage.said(), long.as_secs_f64()))
                            .collect();
                        match did.did {
                            Did::Left => format!("{label}: left as it is: loaded, unchanged and not running"),
                            done => format!(
                                "{label}: {}{}; it ran as {}, and now runs as {} ({})",
                                match done {
                                    Did::Replaced if did.was_loaded => "unloaded, replaced, loaded again",
                                    Did::Replaced => "installed and loaded",
                                    Did::Restarted => "restarted in place",
                                    _ => "found unloaded, loaded",
                                },
                                match did.outside.as_slice() {
                                    [] => String::new(),
                                    outside =>
                                        format!(", after ending process {outside:?}, which ran it outside its agent"),
                                },
                                process(did.before),
                                process(did.now),
                                took.join(", ")
                            ),
                        }
                    })
                }
                ServiceRequest::Stop {
                    label,
                    domain,
                    program,
                    within,
                } => {
                    provable_effect::service::stop(&Launchctl, &own(domain), &label, program.as_deref(), within, &hands)
                        .map(|outside| match outside.as_slice() {
                            [] => format!("{label}: stopped"),
                            outside => {
                                format!(
                                    "{label}: stopped, and process {outside:?}, which ran it outside its agent, ended"
                                )
                            }
                        })
                }
                ServiceRequest::Remove {
                    label,
                    installed,
                    domain,
                    within,
                } => remove(
                    &Launchctl,
                    &own(domain),
                    &label,
                    &kept(installed, &label),
                    within,
                    &pause,
                )
                .map(|there| match there {
                    true => format!("{label}: unloaded, and its property list removed"),
                    false => format!(
                        "{label}: nothing to take away: launchd did not have it, and no property list was there"
                    ),
                }),
            };
            match outcome {
                Ok(said) => {
                    println!("provable machine service: {said}");
                    ExitCode::SUCCESS
                }
                Err(failed) => {
                    eprintln!(
                        "provable machine service: it failed to {}: {}",
                        failed.stage.said(),
                        failed.why
                    );
                    ExitCode::from(1)
                }
            }
        }
        Request::Mark {
            what,
            marks,
            planted,
            files,
        } => {
            use provable_cli::marks;
            let short = |marker: &str| marker.chars().take(12).collect::<String>();
            let done = match what.as_str() {
                // The marker is printed once, here, for whoever plants it; what is kept is
                // its hash and where they said it went.
                "new" => marks::new().and_then(|marker| {
                    let said = planted.as_deref().unwrap_or("not said");
                    let written = marks::register(&marks, &marker, said, None)?;
                    println!("{marker}");
                    eprintln!(
                        "provable mark: marker {} written down as planted: {said}",
                        short(&written.marker)
                    );
                    Ok(0)
                }),
                "plant" => marks::plant(&marks, &files[0], planted.as_deref()).map(|written| {
                    println!(
                        "provable mark: marker {} planted: {}",
                        short(&written.marker),
                        written.planted
                    );
                    0
                }),
                "list" => {
                    let registered = marks::registered(&marks);
                    for marker in &registered {
                        println!(
                            "{} planted {}: {}{}",
                            short(&marker.marker),
                            marker.at,
                            marker.planted,
                            match marks::in_place(marker) {
                                Some(true) => "; in place",
                                Some(false) => "; no longer in its file",
                                None => "",
                            }
                        );
                    }
                    if registered.is_empty() {
                        println!("provable mark: none written down in {}", marks.display());
                    }
                    Ok(0)
                }
                _ if files.iter().any(|file| !file.is_file()) => Err(format!(
                    "{} is not a file",
                    files.iter().find(|file| !file.is_file()).expect("one is not").display()
                )),
                _ => {
                    // Each file by its own path; what is seen is said with where this
                    // machine wrote down that it was planted, when it did.
                    let named: Vec<(String, &PathBuf)> =
                        files.iter().map(|file| (file.display().to_string(), file)).collect();
                    let asked: Vec<(&str, &std::path::Path)> = named
                        .iter()
                        .map(|(name, file)| (name.as_str(), file.as_path()))
                        .collect();
                    let scanned = marks::scan(&asked);
                    let seen: Vec<serde_json::Value> = scanned
                        .seen
                        .iter()
                        .map(|seen| {
                            let mut said = serde_json::to_value(seen).unwrap_or_default();
                            said["planted"] = marks::planted(&marks, &seen.marker).into();
                            said
                        })
                        .collect();
                    println!(
                        "{}",
                        serde_json::json!({ "scanned": scanned.scanned, "bytes": scanned.bytes, "seen": seen, "unread": scanned.unread })
                    );
                    match (scanned.unread.is_empty(), scanned.seen.is_empty()) {
                        (false, _) => Ok(2),
                        (true, false) => Ok(1),
                        (true, true) => Ok(0),
                    }
                }
            };
            match done {
                Ok(status) => ExitCode::from(status),
                Err(why) => fail("mark", why),
            }
        }
        // One turn of the repository's gate, each part by its own command and in this
        // order: a take may move the branch, which the admissions then judge. A part that
        // could not be done does not stop the rest: each says what it found, and the turn
        // ends as the worst of them did.
        Request::Gate(turn) => {
            let provable = match std::env::current_exe() {
                Ok(provable) => provable,
                Err(error) => return fail("gate", format!("where this program is could not be told: {error}")),
            };
            let flake = turn.flake.display().to_string();
            let mut parts: Vec<Vec<String>> = vec![];
            for input in &turn.inputs {
                let mut part: Vec<String> = ["take", "--brief", "--flake", &flake]
                    .iter()
                    .map(|word| (*word).to_owned())
                    .collect();
                part.extend(["--branch".into(), turn.branch.clone()]);
                part.extend(["--remote".into(), turn.remote.clone()]);
                part.extend(["--channel".into(), input.channel.clone()]);
                part.extend(["--project".into(), input.project.clone()]);
                if let Some(wait) = &turn.wait {
                    part.extend(["--wait".into(), wait.to_string()]);
                }
                for key in &input.signed_by {
                    part.extend(["--signed-by".into(), key.clone()]);
                }
                part.extend([input.name.clone(), turn.target.clone()]);
                parts.push(part);
            }
            parts.push(
                ["prove", "--due", "--brief", "--flake", &flake]
                    .iter()
                    .map(|word| (*word).to_owned())
                    .collect(),
            );
            let mut admit: Vec<String> = ["admit", "--due", "--brief", "--flake", &flake]
                .iter()
                .map(|word| (*word).to_owned())
                .collect();
            admit.extend(["--remote".into(), turn.remote.clone()]);
            admit.extend(["--branch".into(), turn.branch.clone()]);
            if let Some(wait) = &turn.wait {
                admit.extend(["--wait".into(), wait.to_string()]);
            }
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
            ExitCode::from(worst)
        }
        Request::Answer(proves) => {
            use provable_cli::answer::Came;
            let say = |what: &str| {
                let now = provable_steps::timestamp(std::time::SystemTime::now());
                println!("{now} provable machine answer {}: {what}", proves.name);
            };
            // What a request came to is said to the gate that made it, and here: it is no
            // failure of this job.
            match provable_cli::answer::answer(&proves, say) {
                Ok(Came::Nothing | Came::Waits { .. }) => ExitCode::SUCCESS,
                Ok(Came::Proved(commit)) => {
                    say(&format!("proved {commit}"));
                    ExitCode::SUCCESS
                }
                Ok(Came::Refused(why)) => {
                    say(&why);
                    ExitCode::SUCCESS
                }
                Ok(Came::Later(why)) => {
                    say(&format!("{why}; next time"));
                    ExitCode::SUCCESS
                }
                Err(why) => fail("machine answer", why),
            }
        }
        Request::Turn(asked, command) => match provable_cli::turn::turn_soon(
            &asked,
            |asked, wait| {
                eprintln!(
                    "provable machine turn: {} waits: {}",
                    asked.name,
                    provable_cli::turn::said(asked, wait)
                );
            },
            |seconds| {
                std::thread::sleep(std::time::Duration::from_secs(seconds));
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |since| since.as_secs())
            },
        ) {
            Err(why) => fail("machine turn", why),
            // Not its turn, as was said: it asks again at its next interval.
            Ok(Err(_)) => ExitCode::from(75),
            Ok(Ok(turn)) => {
                let status = std::process::Command::new(&command[0]).args(&command[1..]).status();
                turn.end();
                match status {
                    Ok(status) => ExitCode::from(status.code().map_or(1, |code| code.clamp(0, 255) as u8)),
                    Err(error) => fail("machine turn", format!("{}: {error}", command[0])),
                }
            }
        },
        Request::HintDrain => {
            match provable_cli::hint::drain_standard_input() {
                0 => {}
                1 => println!("provable machine hint: told to look"),
                hints => println!("provable machine hint: told to look, {hints} times"),
            }
            ExitCode::SUCCESS
        }
        Request::AuthorityWith { name, routes, command } => match authority_with(&name, routes.as_deref(), &command) {
            Ok(code) => code,
            Err(message) => fail("authority", message),
        },
        Request::AuthoritySync {
            flake,
            routes,
            machine,
            keys_only,
        } => {
            let synced = (|| {
                let reference = NixCli.resolve(&flake)?.reference;
                let declared = provable_cli::authorities::declared(&NixCli, &reference)?;
                let routes = machine_routes(routes.as_deref())?;
                match keys_only {
                    true => provable_cli::authorities::make_keys(&flake, &declared, &machine, &routes),
                    false => provable_cli::authorities::sync(&flake, &declared, &machine, &routes),
                }
            })();
            match synced {
                Ok(synced) => {
                    for one in &synced {
                        println!(
                            "provable authority sync: {} {}: {}",
                            one.authority, one.what, one.public
                        );
                    }
                    match synced.iter().any(|one| one.what == "differs") {
                        true => ExitCode::from(1),
                        false => ExitCode::SUCCESS,
                    }
                }
                Err(why) => fail("authority sync", why),
            }
        }
        Request::AuthorityEndorse {
            flake,
            routes,
            name,
            by,
        } => match provable_cli::authorities::endorse(&flake, &name, &by, routes.as_deref()) {
            Ok(()) => {
                println!(
                    "provable authority endorse: {name} endorsed by {by} in {}",
                    flake.join(provable_cli::authorities::LOCK).display()
                );
                ExitCode::SUCCESS
            }
            Err(why) => fail("authority endorse", why),
        },
        Request::AuthorityJwk { name, routes } => {
            let key = machine_routes(routes.as_deref())
                .and_then(|routes| routes.public_key(&name))
                .and_then(|public| provable_trust::vault::jwk(&public));
            match key {
                Ok(key) => {
                    println!("{}", serde_json::json!({ "keys": [key] }));
                    ExitCode::SUCCESS
                }
                Err(message) => fail("authority jwk", message),
            }
        }
        Request::AuthorityAudit {
            routes,
            flake,
            state,
            check,
        } => match authority_audit(routes.as_deref(), &flake, state) {
            Ok(replaceable) if check && replaceable > 0 => ExitCode::from(1),
            Ok(_) => ExitCode::SUCCESS,
            Err(message) => fail("authority audit", message),
        },
        Request::Authority {
            make_key,
            algorithm,
            presence,
            helper,
            out,
        } => match authority(make_key, algorithm.as_deref(), presence, helper, &out) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => fail("authority", message),
        },
        Request::Check(mut options, of_target, then_recheck, observer) => {
            warn_if_stale(&NixCli);
            let began = std::time::Instant::now();
            // A target's checks: the ones it requires of this machine's system, as `admit` runs,
            // as the run's subject declares them: taken once here, and the run is of it.
            let mut offered: Option<Vec<String>> = None;
            if let Some(target) = &of_target {
                let reference = match provable_cli::subject::take(&options.flake, &options.of) {
                    Ok(Some(subject)) => {
                        let reference = subject.reference.clone();
                        options.of = provable_cli::subject::Of::Taken(Box::new(subject));
                        Ok(reference)
                    }
                    Ok(None) => NixCli.resolve(&options.flake).map(|resolved| resolved.reference),
                    Err(why) => Err(why),
                };
                match reference.and_then(|reference| provable_cli::admit::required_checks(&NixCli, &reference, target))
                {
                    Ok(required) if required.checks.is_empty() => {
                        println!(
                            "provable prove: the target {target} requires no check of {}",
                            required.system
                        );
                        return ExitCode::SUCCESS;
                    }
                    Ok(mut required) => {
                        if !options.only.is_empty() {
                            required.checks.retain(|check| options.only.contains(check));
                        }
                        if required.checks.is_empty() {
                            println!(
                                "provable prove: the target {target} requires none of {} of {}",
                                options.only.join(", "),
                                required.system
                            );
                            return ExitCode::SUCCESS;
                        }
                        options.only = required.checks;
                        offered = Some(required.offered);
                    }
                    Err(message) => return fail("prove", message),
                }
            }
            // From here an interrupt stops the running check's processes and ends the run
            // with records, rather than ending provable where it stands.
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => return fail("prove", format!("interrupts cannot be caught: {error}")),
            };
            let ran = match &offered {
                Some(offered) => provable_cli::check::check_required(&NixCli, &options, offered, observer.as_ref()),
                None => provable_cli::check::check_observed(&NixCli, &options, observer.as_ref()),
            };
            match ran {
                Ok(report) => {
                    print(&report, "prove", "checks");
                    // Asked for here, or by the flake for every run; a run that was itself
                    // a recheck has done it.
                    if !report.interrupted
                        && !options.recheck
                        && (then_recheck || flake_rechecks(&options.flake, report.subject.as_ref()))
                    {
                        recheck_behind(&of_the_run(&options, report.subject.as_ref()), began.elapsed());
                    }
                    say_short(&report, "prove");
                    if report.interrupted {
                        ExitCode::from(130)
                    } else if report.all_passed() {
                        ExitCode::SUCCESS
                    } else if report.only_not_now() {
                        // Nothing failed, and not everything was observed.
                        ExitCode::from(NOT_NOW)
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(message) => fail("prove", message),
            }
        }
        Request::Due(mut options) => {
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => return fail("prove --due", format!("interrupts cannot be caught: {error}")),
            };
            // The checks that are due, then a reading on a parent's code for a claim short of
            // them there, then the store's collection, as the scheduler runs them.
            let provable_cli::due::Looked {
                checks: looked,
                readings,
                collection,
            } = provable_cli::due::look(&NixCli, &options);
            for run in readings {
                let parent = provable_cli::git::short(&run.parent);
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
            match looked {
                Ok(provable_cli::due::Due::Nothing(scheduled)) => {
                    let said: Vec<String> = scheduled
                        .iter()
                        .map(|(name, until)| format!("{name} in {}", short_duration(*until)))
                        .collect();
                    match said.is_empty() {
                        true => println!("provable prove --due: no check runs of itself (`on.every`)"),
                        false => println!("provable prove --due: nothing is due; next: {}", said.join(", ")),
                    }
                    ExitCode::SUCCESS
                }
                Ok(provable_cli::due::Due::Ran(report)) => {
                    print(&report, "due", "checks");
                    say_short(&report, "prove --due");
                    if report.interrupted {
                        ExitCode::from(130)
                    } else if report.all_passed() || report.only_not_now() {
                        // What could not observe now is due again at the next look, which
                        // is what `due` is for: no failure.
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(message) => fail("prove --due", message),
            }
        }
        Request::Root(asked) => run_root(asked),
        Request::Gc { cache, binary_cache } => {
            let store = say_collection(provable_cli::collect::look(&NixCli, &cache, true), "gc");
            let collected = binary_cache.map_or(0, |binary_cache| collect_binary_cache(&cache, &binary_cache));
            ExitCode::from(store.max(collected))
        }
        Request::Change {
            flake,
            state,
            cache,
            target,
            commit,
            board,
            machines,
            takers,
            signed_by,
            wait,
            json,
        } => {
            use provable_cli::change::{Asked, State, change, said};
            let fail = |what: String| fail("show change", what);
            let named = format!("{commit}^{{commit}}");
            let Ok(whole) = provable_cli::git::git(&flake, &["rev-parse", "--verify", "--quiet", &named]) else {
                return fail(format!("{commit:?} names no commit of {}", flake.display()));
            };
            let mut channels = provable_cli::change::published(&flake);
            // The target, when not said: the one judged here or published by a remote.
            let target = match target {
                Some(target) => target,
                None => {
                    let judged = std::fs::read_dir(state.join("admissions"))
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter_map(|entry| entry.file_name().into_string().ok());
                    let published = channels
                        .iter()
                        .filter_map(|published| published.channels.as_ref().ok())
                        .flatten()
                        .map(|(target, _)| target.clone());
                    let mut targets: std::collections::BTreeSet<String> = judged.chain(published).collect();
                    match targets.len() {
                        0 | 1 => targets.pop_first().unwrap_or_else(|| "main".into()),
                        _ => {
                            return fail(format!(
                                "this repository's targets are {}: say which with --target",
                                targets.into_iter().collect::<Vec<_>>().join(", ")
                            ));
                        }
                    }
                }
            };
            let cache = cache.or_else(provable_cli::cache::CacheConfig::default_root);
            let deploy = provable_cli::deploy::default_root();
            // Who takes this repository, and by which keys, as the machine's file says.
            let declared = provable_cli::machine::known().followers(&flake);
            // Another machine's word for what it deploys and takes: its own status.
            let ask = |machine: &String| provable_cli::reach::status(machine);
            // The board: the newest changes, each read as one is, with every machine asked
            // once for all of them; as a page, or as the documents it is drawn from.
            if let Some(count) = board {
                let said_by: Vec<(String, Result<serde_json::Value, String>)> =
                    machines.iter().map(|machine| (machine.clone(), ask(machine))).collect();
                let fetched = provable_cli::brought::Fetched::default();
                let changes: Vec<provable_cli::change::Change> = provable_cli::change::recent(&flake, count)
                    .iter()
                    .map(|commit| {
                        change(&Asked {
                            repository: &flake,
                            state: &state,
                            target: &target,
                            commit,
                            cache: cache.as_deref(),
                            deploy: deploy.as_deref(),
                            machines: &said_by,
                            takers: &takers,
                            signed_by: &signed_by,
                            declared: &declared,
                            channels: &channels,
                            fetched: &fetched,
                        })
                    })
                    .collect();
                let of = flake
                    .canonicalize()
                    .ok()
                    .and_then(|folder| folder.file_name().map(|name| name.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| flake.display().to_string());
                let out = match json {
                    true => serde_json::to_string_pretty(&changes).expect("plain data"),
                    false => provable_cli::change::board(
                        &changes,
                        &format!("{of}, target {target}"),
                        &provable_steps::timestamp(std::time::SystemTime::now()),
                    ),
                };
                // A reader that has read enough closes the pipe, which is no failure.
                let _ = std::io::Write::write_all(&mut std::io::stdout().lock(), format!("{out}\n").as_bytes());
                return ExitCode::SUCCESS;
            }
            let began = std::time::Instant::now();
            let mut before: Option<provable_cli::change::Change> = None;
            let found = loop {
                let said_by: Vec<(String, Result<serde_json::Value, String>)> =
                    machines.iter().map(|machine| (machine.clone(), ask(machine))).collect();
                let found = change(&Asked {
                    repository: &flake,
                    state: &state,
                    target: &target,
                    commit: &whole,
                    cache: cache.as_deref(),
                    deploy: deploy.as_deref(),
                    machines: &said_by,
                    takers: &takers,
                    signed_by: &signed_by,
                    declared: &declared,
                    channels: &channels,
                    fetched: &Default::default(),
                });
                // A change that waits may yet move, and one that could not be looked at may
                // yet be; one that is done or held will not.
                if !found.stands.unsettled() || began.elapsed().as_secs() >= wait {
                    break found;
                }
                // What the wait sees, on standard error as it sees it: all of it at first,
                // then what changed.
                let news = match &before {
                    None => said(&found),
                    Some(before) => provable_cli::change::moved(before, &found),
                };
                if !news.is_empty() {
                    eprintln!("at {}:", provable_steps::timestamp(std::time::SystemTime::now()));
                    news.iter().for_each(|line| eprintln!("{line}"));
                }
                before = Some(found);
                std::thread::sleep(std::time::Duration::from_secs(5));
                channels = provable_cli::change::published(&flake);
            };
            match json {
                true => println!("{}", serde_json::to_string_pretty(&found).expect("plain data")),
                false => said(&found).iter().for_each(|line| println!("{line}")),
            }
            match found.stands {
                State::Done => ExitCode::SUCCESS,
                _ => ExitCode::from(1),
            }
        }
        Request::Converge {
            cache,
            machines,
            hints,
            wait,
            json,
        } => {
            use provable_cli::change::State;
            use provable_cli::converge;
            let Some(cache) = cache.or_else(provable_cli::cache::CacheConfig::default_root) else {
                return fail("converge", "this machine has no cache folder: say where with --cache");
            };
            let options = converge::Options {
                cache,
                deploy: provable_cli::deploy::default_root(),
                machines,
                hints: match hints.is_empty() {
                    true => told_to_look(),
                    false => hints,
                },
                wait: std::time::Duration::from_secs(wait),
            };
            let found = converge::wait(&options, &mut |line| eprintln!("{line}"));
            match json {
                true => println!("{}", serde_json::to_string_pretty(&found).expect("plain data")),
                false => converge::said(&found).iter().for_each(|line| println!("{line}")),
            }
            match found.stands {
                State::Done => ExitCode::SUCCESS,
                State::Held => ExitCode::from(1),
                State::Waiting => ExitCode::from(NOT_NOW),
                State::Unread | State::NotSeen => ExitCode::from(2),
            }
        }
        request @ (Request::Costs { .. } | Request::Keys { .. }) => {
            let lines = match request {
                Request::Costs {
                    state,
                    runs,
                    json,
                    check: Some(check),
                } => {
                    let costs = provable_cli::costs::of_check(&state, runs, &check);
                    match json {
                        true => vec![serde_json::to_string_pretty(&costs).expect("plain data")],
                        false => provable_cli::costs::check_said(&costs, &state),
                    }
                }
                Request::Costs { state, runs, json, .. } => {
                    let costs = provable_cli::costs::costs(&state, runs);
                    match json {
                        true => vec![serde_json::to_string_pretty(&costs).expect("plain data")],
                        false => provable_cli::costs::said(&costs, &state),
                    }
                }
                Request::Keys { state, runs, json } => {
                    let keys = provable_cli::keys::keys(&state, runs);
                    match json {
                        true => vec![serde_json::to_string_pretty(&keys).expect("plain data")],
                        false => provable_cli::keys::said(&keys, &state),
                    }
                }
                _ => unreachable!("matched above"),
            };
            // A reader that has read enough (`| head`) closes the pipe: that ends the
            // saying, and is no failure.
            let mut out = std::io::stdout().lock();
            for line in lines {
                if std::io::Write::write_all(&mut out, format!("{line}\n").as_bytes()).is_err() {
                    break;
                }
            }
            ExitCode::SUCCESS
        }
        Request::Build(options) => match build(&NixCli, &options) {
            Ok(built) => say_built(&built, &options.state),
            Err(message) => fail("prove --builds", message),
        },
        Request::Evidence(options, lean, json) => match provable_cli::evidence::gather(&options) {
            Ok(chain) => {
                if let Some(file) = &lean
                    && let Err(error) = std::fs::write(file, provable_cli::evidence::lean(&chain))
                {
                    return fail("show evidence", format!("{}: {error}", file.display()));
                }
                if json {
                    let said = provable_cli::evidence::json(&chain);
                    println!("{}", serde_json::to_string_pretty(&said).expect("JSON"));
                    return match provable_cli::evidence::complete(&chain) {
                        true => ExitCode::SUCCESS,
                        false => ExitCode::from(1),
                    };
                }
                say_evidence(&chain)
            }
            Err(message) => fail("show evidence", message),
        },
        Request::Ask(options, checks, withdraws) => say_asked(&options, &checks, withdraws),
        Request::Outstanding(options) => match provable_cli::outstanding::outstanding(&NixCli, &options) {
            Ok(outstanding) => {
                use provable_cli::outstanding::{passed, said};
                for line in said(&options.target, &outstanding) {
                    println!("{line}");
                }
                ExitCode::from(passed(&outstanding).map_or(2, |passed| u8::from(!passed)))
            }
            Err(message) => fail("show due", message),
        },
        Request::Taking(options, waits, request) => {
            let request = request.as_deref();
            let (told, what) = match &waits {
                None => (
                    provable_cli::gate::taking(&NixCli, &options, request),
                    "took the request",
                ),
                Some(on) => (
                    provable_cli::gate::waiting(&NixCli, &options, request, on),
                    "has the request and waits for its turn",
                ),
            };
            match told {
                Ok(true) => {
                    println!("provable admit: said that this machine {what}, for the gate that asked");
                    ExitCode::SUCCESS
                }
                Ok(false) => {
                    println!(
                        "provable admit: nothing to say: it was said already, or the target names no one to sign it"
                    );
                    ExitCode::SUCCESS
                }
                Err(message) => fail(
                    "admit",
                    format!("it could not be said that this machine {what}: {message}"),
                ),
            }
        }
        // A machine that was asked judges its part, and publishes nothing.
        Request::Judge(options, request) => match match &request {
            None => gate(&NixCli, &options),
            Some(request) => provable_cli::gate::judge(&NixCli, &options, Some(request), Default::default()),
        } {
            Ok(report) => say_gated(&report, &options.state),
            Err(message) => fail("admit", message),
        },
        Request::Recheck(mut options, budget, observer) => {
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => return fail("prove --recheck", format!("interrupts cannot be caught: {error}")),
            };
            match provable_cli::recheck::run(&NixCli, &options, budget, observer.as_ref(), &mut |report| {
                print(report, "prove", "checks")
            }) {
                Ok(done) if done.another => {
                    println!("provable prove --recheck: another recheck of this checkout is running");
                    ExitCode::SUCCESS
                }
                Ok(done) => {
                    println!(
                        "provable prove --recheck: {} passes ran again in up to {}s, {} failed under the same key, {} passed and made other outputs; runs: {}",
                        done.tally.rechecked,
                        budget.as_secs(),
                        done.tally.contradicted,
                        done.tally.outputs_differed,
                        done.runs.join(" ")
                    );
                    ExitCode::SUCCESS
                }
                Err(message) => fail("prove --recheck", message),
            }
        }
        Request::Take(taking, mut options) => {
            warn_if_stale(&NixCli);
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => return fail("take", format!("interrupts cannot be caught: {error}")),
            };
            let state = options.state.clone();
            // The commit that moves the lock is admitted as `provable admit` admits one, in
            // the checkout made for it, with this repository's records.
            let mut admit_there = |checkout: &std::path::Path, attempt: &str| {
                let there = AdmitOptions {
                    flake: checkout.into(),
                    state: options.state.clone(),
                    target: options.target.clone(),
                    cache: options.cache.clone(),
                    binary_cache: options.binary_cache.clone(),
                    wait: options.wait,
                    hints: options.hints.clone(),
                    interrupted: options.interrupted.clone(),
                    jobs: options.jobs,
                    of: Default::default(),
                };
                let mut said = |step: Step| match step {
                    // The end of the take says it.
                    Step::OffLine { .. } => {}
                    Step::Checked(report) => print(report, "prove", "checks"),
                    Step::Built(built) => {
                        let _ = say_built(built, &state);
                    }
                    Step::Gated(report) => {
                        let _ = say_gated(report, &state);
                    }
                };
                let onto = provable_cli::nix::Land {
                    remote: taking.remote.clone(),
                    branch: taking.branch.clone(),
                };
                provable_cli::attempt::admit(&NixCli, &there, Some(&onto), Some(attempt), &mut said)
            };
            use provable_cli::take::Took;
            // What the repository says moves with the input runs in its development shell,
            // in the take's checkout, told the commit taken.
            let mut also = |checkout: &std::path::Path, words: &[String], commit: &str| -> Result<(), String> {
                let provable = std::env::current_exe().map_err(|e| format!("this program: {e}"))?;
                let output = std::process::Command::new(provable)
                    .args(["shell", "--flake"])
                    .arg(checkout)
                    .arg("--")
                    // `{commit}` in a word is the commit taken.
                    .args(words.iter().map(|word| word.replace("{commit}", commit)))
                    .current_dir(checkout)
                    .stdin(std::process::Stdio::null())
                    .output()
                    .map_err(|e| format!("{}: {e}", words.join(" ")))?;
                match output.status.success() {
                    true => Ok(()),
                    false => {
                        let said = String::from_utf8_lossy(&output.stderr);
                        let last: Vec<&str> = said.lines().rev().take(8).collect();
                        Err(format!(
                            "{}: {}",
                            output.status,
                            last.into_iter().rev().collect::<Vec<_>>().join(" | ")
                        ))
                    }
                }
            };
            let took = provable_cli::take::take(&NixCli, &taking, &mut admit_there, &mut also);
            // The machine's status says how the take ended, and what it brought.
            provable_cli::check::publish_status(&options.cache.root, &taking.state);
            match took {
                Ok(Took::NoChannel { url, reference }) => {
                    println!(
                        "provable take: {url} has no {reference} yet; nothing to take for {}",
                        taking.input
                    );
                    ExitCode::SUCCESS
                }
                Ok(Took::NotYet { commit, fetches }) => {
                    println!(
                        "provable take: the channel of {} admitted {commit}, and the input still fetches {fetches}: \
                         what it names has not moved yet; nothing taken, and it is looked at again",
                        taking.input
                    );
                    ExitCode::SUCCESS
                }
                Ok(Took::Current { commit }) => {
                    println!(
                        "provable take: {} is at {commit}, the commit its channel admitted; nothing to take",
                        taking.input
                    );
                    ExitCode::SUCCESS
                }
                Ok(Took::Held(before)) => {
                    println!(
                        "provable take: {} is held at {}: {} was tried at {} from this commit of {} ({}) and ended {}: {}. \
                         It is tried again when the channel names another commit or {} moves",
                        taking.input,
                        before.from,
                        before.commit,
                        before.at,
                        before.branch,
                        before.branch_at,
                        before.ended.name(),
                        before.said,
                        before.branch
                    );
                    ExitCode::from(1)
                }
                Ok(Took::Tried(record)) => {
                    println!("provable take: {}: {}", record.ended.name(), record.said);
                    // What it brought, one commit that claims something to a line.
                    for line in record.span.iter().flat_map(|span| span.said()) {
                        println!("  {line}");
                    }
                    if let Some(why) = &record.span_unread {
                        println!("  what it brings could not be read: {why}");
                    }
                    // The input's repository, where one here admitted the commit, is told.
                    for told in
                        provable_cli::take::tell_input(&options.cache.root, &taking.flake, &taking.channel, &record)
                    {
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
                        &record.took(),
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
                    match record.ended {
                        provable_cli::take::TakeEnded::Admitted { .. } => ExitCode::SUCCESS,
                        _ => ExitCode::from(1),
                    }
                }
                Err(message) => fail("take", message),
            }
        }
        Request::Landed(looking, mut options) => {
            use provable_cli::landed::{Asks, Looked};
            warn_if_stale(&NixCli);
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => return fail("admit --due", format!("interrupts cannot be caught: {error}")),
            };
            let system = NixCli.system().unwrap_or_default();
            let state = options.state.clone();
            // Each target is admitted as `provable admit` admits one, in the checkout made
            // for the look, with this repository's records.
            let mut admit_there = |checkout: &std::path::Path, target: &str, asks: Asks| {
                let there = AdmitOptions {
                    flake: checkout.into(),
                    target: target.to_owned(),
                    state: options.state.clone(),
                    cache: options.cache.clone(),
                    binary_cache: options.binary_cache.clone(),
                    wait: match asks {
                        Asks::Others => options.wait,
                        Asks::Nobody => Some(std::time::Duration::ZERO),
                    },
                    hints: options.hints.clone(),
                    interrupted: options.interrupted.clone(),
                    jobs: options.jobs,
                    of: Default::default(),
                };
                // Whether what the gate found wanting is all another system's to make, and
                // was waited for and did not come: a machine of that system may yet make it,
                // with no new commit. What no machine could make (a build that reads the
                // flake's revision), or one answered that it could not, is not waited for,
                // and asking again would end the same.
                // Where nobody was asked or waited for now, it may come all the same.
                let mut elsewhere = false;
                let mut said = |step: Step| match step {
                    Step::OffLine { off, .. } => eprintln!("provable admit --due: {target}: {}", off.said()),
                    Step::Checked(report) => print(report, "prove", "checks"),
                    Step::Built(built) => {
                        let _ = say_built(built, &state);
                    }
                    Step::Gated(report) => {
                        let unmet: Vec<_> = report.admission.requirements.iter().filter(|r| !r.met).collect();
                        let may_come = |on: &str| {
                            asks == Asks::Nobody
                                || report.waited.iter().any(|wait| {
                                    wait.system == on && !wait.held && (wait.said.is_none() || wait.other_keys)
                                })
                        };
                        elsewhere =
                            !unmet.is_empty() && unmet.iter().all(|r| r.system != system && may_come(&r.system));
                        let _ = say_gated(report, &state);
                    }
                };
                let ended = provable_cli::attempt::admit(&NixCli, &there, None, None, &mut said)?;
                let again = match ended.came {
                    Came::Error => return Err(ended.said),
                    // Off its line until the branch or the channel moves, which a new look sees.
                    Came::OffLine => false,
                    Came::Admitted | Came::BuildsFailed | Came::ChecksFailed => false,
                    Came::NotPublished | Came::Interrupted | Came::CutShort => true,
                    Came::Refused => elsewhere,
                };
                Ok(provable_cli::landed::Judged {
                    came: ended.came,
                    again,
                })
            };
            let looked = provable_cli::landed::look(&NixCli, &looking, &mut admit_there);
            provable_cli::check::publish_status(&options.cache.root, &options.state);
            let branch = format!("{} of {}", looking.branch, looking.remote);
            match looked {
                Ok(Looked::Settled { commit }) => {
                    if !brief() {
                        println!(
                            "provable admit --due: {branch} names {commit}, which every target that judges it has judged"
                        );
                    }
                    ExitCode::SUCCESS
                }
                Ok(Looked::Waiting { commit, seconds }) => {
                    if !brief() {
                        println!(
                            "provable admit --due: {branch} names {commit}; what is not admitted there yet is asked again in {seconds}s"
                        );
                    }
                    ExitCode::SUCCESS
                }
                Ok(Looked::NoTarget { commit }) => {
                    if !brief() {
                        println!("provable admit --due: no target of {commit} judges {branch} (on.branch)");
                    }
                    ExitCode::SUCCESS
                }
                Ok(Looked::Admitted {
                    commit,
                    targets,
                    earlier,
                }) => {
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
                    if all { ExitCode::SUCCESS } else { ExitCode::from(1) }
                }
                Err(message) => fail("admit --due", message),
            }
        }
        Request::Admit(mut options, then_recheck, attempt) => {
            warn_if_stale(&NixCli);
            let began = std::time::Instant::now();
            // What is admitted, taken once, first: its checks, builds and judgement, and the
            // recheck behind it, are all of this commit (docs/design.md, A run's subject).
            let asked = match &options.of {
                provable_cli::subject::Of::Rev(rev) => rev.clone(),
                _ => "HEAD".to_owned(),
            };
            let subject = match provable_cli::subject::take(&options.flake, &provable_cli::subject::Of::Rev(asked)) {
                Ok(Some(subject)) => subject,
                Ok(None) => {
                    eprintln!(
                        "provable admit: {} is not in a Git repository, so it has no commit to admit",
                        options.flake.display()
                    );
                    return ExitCode::from(2);
                }
                Err(why) => return fail("admit", why),
            };
            // Said first as well as by the gate: until it lands, the message can be amended.
            if let Ok(Some(said)) = provable_cli::claims::unread_of(&options.flake, &subject.commit) {
                println!("claims: warning: {said}");
            }
            options.of = provable_cli::subject::Of::Rev(subject.commit.clone());
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => return fail("admit", format!("interrupts cannot be caught: {error}")),
            };
            let state = options.state.clone();
            // The target may ask for the recheck itself (`recheckAfter`).
            let asked = std::cell::Cell::new(then_recheck);
            // What the gate spent waiting for another machine is none of this run's work: the
            // recheck's time is a share of the work.
            let waited = std::cell::Cell::new(0u64);
            let mut said = |step: Step| match step {
                // The last line says it.
                Step::OffLine { ends: true, .. } => {}
                Step::OffLine { off, ends: false } => eprintln!(
                    "provable admit: warning: {}, or the channel stays where it is",
                    off.said()
                ),
                Step::Checked(report) => print(report, "prove", "checks"),
                Step::Built(built) => {
                    let _ = say_built(built, &state);
                }
                Step::Gated(report) => {
                    asked.set(asked.get() || report.recheck_after);
                    waited.set(report.waited.iter().map(|wait| wait.seconds).max().unwrap_or(0));
                    let _ = say_gated(report, &state);
                }
            };
            let ended = provable_cli::attempt::admit(&NixCli, &options, None, attempt.as_deref(), &mut said);
            // The machine's status says what the gate decided, after the checks' run said
            // what they found.
            provable_cli::check::publish_status(&options.cache.root, &options.state);
            if ended
                .as_ref()
                .is_ok_and(|ended| !matches!(ended.came, Came::OffLine | Came::Interrupted | Came::Error))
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
            match ended {
                Ok(ended) => match ended.came {
                    Came::Admitted => ExitCode::SUCCESS,
                    Came::Interrupted => ExitCode::from(130),
                    Came::Error => fail("admit", ended.said),
                    _ => {
                        println!("provable admit: {}", ended.said);
                        ExitCode::from(1)
                    }
                },
                Err(message) => fail("admit", message),
            }
        }
        Request::Attempt {
            flake,
            state,
            target,
            name,
            json,
        } => match provable_cli::attempt::show(&flake, &state, &target, name.as_deref()) {
            Ok(Some(shown)) => {
                match json {
                    true => println!(
                        "{}",
                        String::from_utf8_lossy(&provable_records::encode(&shown).expect("JSON"))
                    ),
                    false => println!("provable show attempt: {}", shown.said()),
                }
                ExitCode::SUCCESS
            }
            Ok(None) => {
                println!("provable show attempt: no such attempt on {target} is recorded here");
                ExitCode::from(1)
            }
            Err(why) => fail("show attempt", why),
        },
        Request::Run(options) => {
            warn_if_stale(&NixCli);
            let prepared = match prepare_run(&NixCli, &options) {
                Ok(prepared) => prepared,
                Err(message) => return fail("run", message),
            };
            eprintln!(
                "provable run: {} in {} (scratch {}, kept until its next run)",
                options.check,
                prepared.directory.display(),
                prepared.scratch.display()
            );
            match start(&prepared) {
                Ok(status) => {
                    eprintln!(
                        "provable run: {status}; scratch kept until its next run at {}",
                        prepared.scratch.display()
                    );
                    // A signal has no exit code; 128 + its number is what a shell reports.
                    use std::os::unix::process::ExitStatusExt;
                    let code = status.code().or(status.signal().map(|s| 128 + s)).unwrap_or(1);
                    ExitCode::from(u8::try_from(code).unwrap_or(1))
                }
                Err(error) => fail("run", format!("{} could not be started: {error}", prepared.program)),
            }
        }
        Request::Update(options, only) => {
            warn_if_stale(&NixCli);
            match update(&NixCli, &options, &only) {
                Ok(updated) => {
                    for check in &updated {
                        for (path, written) in &check.files {
                            let what = if *written { "written" } else { "already up to date" };
                            println!("provable update: {}: {path} {what}", check.check);
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(message) => fail("update", message),
            }
        }
        Request::ShellEnv {
            flake: _,
            attribute,
            cache,
            format,
            within,
            deferred: _,
        } if !within.is_empty() => {
            say_command_used(&cache);
            // A prompt: where the session is decides the project, and a shell that cannot be
            // loaded is said, never a reason for the prompt to fail.
            let here = match std::env::current_dir() {
                Ok(here) => here,
                Err(error) => return fail("shell-env", format!("the current directory: {error}")),
            };
            let prompt = hook::prompt(
                &NixCli,
                &here,
                &within,
                attribute.as_deref(),
                &cache,
                format.unwrap_or(Format::Posix),
                &|name| std::env::var(name).ok(),
            );
            if let Some(said) = prompt.said {
                eprintln!("{said}");
            }
            print!("{}", prompt.evaluate);
            ExitCode::SUCCESS
        }
        Request::ShellEnv {
            flake,
            attribute,
            cache,
            format,
            within: _,
            deferred,
        } => {
            let lines = if deferred {
                std::env::current_exe()
                    .map_err(|error| format!("provable's own path: {error}"))
                    .and_then(|provable| hook::deferred(&NixCli, &provable, &flake, attribute.as_deref(), &cache))
            } else {
                say_command_used(&cache);
                match format {
                    None => shell_env(&NixCli, &flake, attribute.as_deref(), &cache),
                    Some(format) => session(&NixCli, &flake, attribute.as_deref(), &cache)
                        .map(|session| hook::exports(&session, format, |name| std::env::var(name).ok())),
                }
            };
            match lines {
                Ok(lines) => {
                    print!("{lines}");
                    ExitCode::SUCCESS
                }
                Err(message) => fail("shell-env", message),
            }
        }
        Request::ShellHook { shell, within, cache } => {
            let script = std::env::current_exe()
                .map_err(|error| format!("provable's own path: {error}"))
                .and_then(|provable| {
                    let mut folders = vec![];
                    for dir in &within {
                        folders.push(dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))?);
                    }
                    let attribute = provable_cli::run::default_shell(&NixCli.system()?);
                    hook::hold_command(&NixCli, &provable, &cache)?;
                    Ok(hook::script(shell, &provable, &folders, &attribute, &cache))
                });
            match script {
                Ok(script) => {
                    print!("{script}");
                    ExitCode::SUCCESS
                }
                Err(message) => fail("shell-hook", message),
            }
        }
        Request::Shell {
            flake,
            attribute,
            cache,
            mut command,
        } => {
            let session = match session(&NixCli, &flake, attribute.as_deref(), &cache) {
                Ok(session) => session,
                Err(message) => return fail("shell", message),
            };
            if command.is_empty() {
                // The caller's own interactive shell, as the system names it.
                command.push(
                    std::env::var("SHELL")
                        .ok()
                        .filter(|s| !s.is_empty())
                        .unwrap_or("/bin/sh".into()),
                );
            }
            match start_session(&session, &command) {
                Ok(status) => {
                    use std::os::unix::process::ExitStatusExt;
                    let code = status.code().or(status.signal().map(|s| 128 + s)).unwrap_or(1);
                    ExitCode::from(u8::try_from(code).unwrap_or(1))
                }
                Err(error) => fail("shell", format!("{} could not be started: {error}", command[0])),
            }
        }
    }
}

/// Mark this `provable` used by the session that called it. A mark that cannot be made is
/// said and stops nothing: the command still gets its shell.
fn say_command_used(cache: &std::path::Path) {
    let marked = std::env::current_exe()
        .map_err(|error| format!("provable's own path: {error}"))
        .and_then(|provable| hook::command_used(&NixCli, &provable, cache));
    if let Err(error) = marked {
        eprintln!("provable shell-env: this provable could not be marked used: {error}");
    }
}

/// Call the deployment's verify command, say what it answered, and return whether the deployed
/// path is verified. `asked`: say also why nothing was verified. The agent's output is its log:
/// there only what changed.
/// The deployment's log, when what a run says goes there as well as to standard output: a
/// run by hand, or by a configuration's activation, of a deployment that has a log. The
/// agent's own standard output is that log already.
static DEPLOY_LOG: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Say `text` of a deployment: to standard output, and to its log when this run is not the
/// agent's, so that the log holds every deployment whoever ran it.
fn said(text: &str) {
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
fn run_when_due(root: &std::path::Path, name: &str, options: &DeployRunOptions) -> Result<Ran, String> {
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

fn verify_and_say(root: &std::path::Path, name: &str, agent: bool, asked: bool) -> Result<bool, String> {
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

fn deploy_main(request: DeployRequest) -> ExitCode {
    let Some(root) = deploy::default_root() else {
        return fail("deploy", "HOME is not set");
    };
    let fail = |message: String| fail("deploy", message);
    let now = || provable_steps::timestamp(std::time::SystemTime::now());
    // What a channel offers is read first, and is then wanted as if it had been told.
    let request = match request {
        DeployRequest::WantOffered(mut wanted, from, store) => {
            let read = deploy::folder_of(&root, &wanted.name).and_then(|dir| provable_cli::offered::read(&dir, &from));
            let said = match &read {
                Ok(_) => None,
                Err(why) => Some(why.as_str()),
            };
            if let Err(message) = deploy::refused(&root, &wanted.name, said) {
                return fail(message);
            }
            match read {
                Err(why) => {
                    eprintln!("{} provable deploy {}: {why}", now(), wanted.name);
                    return ExitCode::from(1);
                }
                Ok(None) => {
                    println!(
                        "{} provable deploy {}: no {} in {} yet",
                        now(),
                        wanted.name,
                        provable_cli::channel::reference(&from.target),
                        from.url
                    );
                    return ExitCode::SUCCESS;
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
        told => told,
    };
    match request {
        DeployRequest::WantOffered(..) => unreachable!("read above"),
        DeployRequest::Want(wanted) => match deploy::want(&root, &wanted) {
            Ok(true) => {
                println!(
                    "{} provable deploy {}: wants {} ({}); pending",
                    now(),
                    wanted.name,
                    wanted.path,
                    wanted.commit
                );
                ExitCode::SUCCESS
            }
            Ok(false) => ExitCode::SUCCESS,
            Err(message) => fail(message),
        },
        DeployRequest::Run(name, options) => match run_when_due(&root, &name, &options) {
            Ok(Ran::NothingWanted) => {
                if !options.agent {
                    println!("provable deploy {name}: nothing wanted yet");
                }
                ExitCode::SUCCESS
            }
            Ok(Ran::AlreadyDeployed) => {
                if !options.agent {
                    println!("provable deploy {name}: already deployed");
                }
                // Deployed is `run`'s answer; what the verify command says is told and recorded.
                match verify_and_say(&root, &name, options.agent, false) {
                    Ok(_) => ExitCode::SUCCESS,
                    Err(message) => fail(message),
                }
            }
            Ok(Ran::Held(held, not)) => {
                if !options.agent {
                    println!("provable deploy {name}: {}", deploy::said_held(&name, &held, &not));
                }
                ExitCode::SUCCESS
            }
            Ok(Ran::Attempted {
                outcome,
                exit,
                record,
                output,
                held,
                authorized,
            }) => {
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
                if outcome == deploy::Outcome::Deployed
                    && let Err(message) = verify_and_say(&root, &name, options.agent, false)
                {
                    return fail(message);
                }
                match outcome {
                    _ if options.agent => ExitCode::SUCCESS,
                    deploy::Outcome::Deployed => ExitCode::SUCCESS,
                    _ => ExitCode::from(1),
                }
            }
            Err(message) => fail(message),
        },
        DeployRequest::Verify(name, agent) => match verify_and_say(&root, &name, agent, true) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) if agent => ExitCode::SUCCESS,
            Ok(false) => ExitCode::from(1),
            Err(message) => fail(message),
        },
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
            match made {
                Ok(said) => {
                    println!("{} provable deploy {name}: {said}", now());
                    ExitCode::SUCCESS
                }
                Err(message) => fail(message),
            }
        }
        DeployRequest::Confirm { name, id, by } => {
            let by = by
                .or_else(|| std::env::var("USER").ok())
                .unwrap_or_else(|| "someone".into());
            match deploy::confirm(&root, &name, &id, &by) {
                Ok((file, held)) => {
                    println!(
                        "{} provable deploy {name}: {by} confirmed {id} ({}); confirmations/{file}",
                        now(),
                        held.hold.summary
                    );
                    ExitCode::SUCCESS
                }
                Err(message) => fail(message),
            }
        }
        DeployRequest::Revoke(name, by) => {
            let by = by
                .or_else(|| std::env::var("USER").ok())
                .unwrap_or_else(|| "someone".into());
            match deploy::revoke(&root, &name, &by) {
                Ok(live) => {
                    println!(
                        "{} provable deploy {name}: revoked: {live} approval(s) or blessing(s) were in force, and none is now",
                        now()
                    );
                    ExitCode::SUCCESS
                }
                Err(message) => fail(message),
            }
        }
        DeployRequest::Status(name) => match deploy::status(&root, &name) {
            Ok(status) => {
                println!("{}", serde_json::to_string(&status).unwrap_or_default());
                if status.done {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                }
            }
            Err(message) => fail(message),
        },
        DeployRequest::Wait(name, options) => match deploy::wait(&root, &name, &options) {
            Ok(Ok(status)) => {
                // The wanted commit is the one waited for; the path may have been put into
                // place for an earlier commit that offered the same path.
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
                ExitCode::SUCCESS
            }
            Ok(Err(why)) => {
                eprintln!("provable deploy {name}: {why}");
                ExitCode::from(1)
            }
            Err(message) => fail(message),
        },
    }
}
