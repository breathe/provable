//! `provable`: the command. What was typed is read into a `Request` (asked.rs), and carried
//! out here with the library.

use provable_cli::admit::{AdmitOptions, Step};
use provable_cli::asked::{
    ChangeAsked, CollectedCache, DeployRequest, GateTurn, Request, RootAsked, RootRemote, ServiceAsked, ServiceRequest,
    USAGE, told_to_look,
};
use provable_cli::build::{LockOutcome, build};
use provable_cli::channel::Published;
use provable_cli::check::{Options, Report};
use provable_cli::deploy::{self, Ran, RunOptions as DeployRunOptions, machine_routes};
use provable_cli::gate::{GateOptions, gate};
use provable_cli::hook::{self, Format};
use provable_cli::nix::{Nix, NixCli};
use provable_cli::run::{SHELL_VARIABLE, prepare_run, session, shell_env, stale_shell, start, start_session, update};
use provable_cli::{eprintln, print, println};
use provable_observation::observer::Asked as Observer;
use provable_steps::attempt::Came;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The exit status of `provable prove` when nothing failed but a check said it could not
/// observe now (`notNow`): sysexits' "try again later".
const NOT_NOW: u8 = 75;

/// How a command ended: its exit status, or why it could not be done.
type Done = Result<ExitCode, String>;

/// The exit status of `done`. Why it could not be done is said, as `command`.
fn ended(command: &str, done: Done) -> ExitCode {
    done.unwrap_or_else(|why| {
        eprintln!("provable {command}: {why}");
        ExitCode::from(2)
    })
}

/// 0 when all is `well`, and 1 when not.
fn zero_if(well: bool) -> ExitCode {
    ExitCode::from(u8::from(!well))
}

/// How a program that was started ended, as a shell reports it: a signal has no exit code,
/// and is 128 and its number.
fn status_of(status: std::process::ExitStatus) -> ExitCode {
    use std::os::unix::process::ExitStatusExt;
    let code = status.code().or(status.signal().map(|s| 128 + s)).unwrap_or(1);
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

/// Print `found` as one JSON document, or as the lines `said` makes of it.
fn say(json: bool, found: &impl serde::Serialize, said: impl FnOnce() -> Vec<String>) {
    match json {
        true => println!("{}", serde_json::to_string_pretty(found).expect("plain data")),
        false => said().iter().for_each(|line| println!("{line}")),
    }
}

/// From here an interrupt raises this flag, which stops the running check's processes and
/// ends the run with records, rather than ending provable where it stands.
fn interrupts() -> Result<std::sync::Arc<std::sync::atomic::AtomicBool>, String> {
    provable_supervise::interrupt_flag().map_err(|error| format!("interrupts cannot be caught: {error}"))
}

fn this_program() -> Result<PathBuf, String> {
    std::env::current_exe().map_err(|error| format!("provable's own path: {error}"))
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
    let helper = match helper {
        Some(program) => provable_trust::hardware::Helper { program },
        None => machine_routes(None)?
            .helper
            .ok_or("no helper: give --helper PROGRAM, or name in PROVABLE_AUTHORITIES a routes file that has one")?,
    };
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
    Ok(status_of(status))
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

/// Who asks, when it is not said: the person whose session this is.
fn or_user(by: Option<String>) -> String {
    by.or_else(|| std::env::var("USER").ok())
        .unwrap_or_else(|| "someone".into())
}

fn run_root(asked: RootAsked) -> Done {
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
fn say_asked(options: &GateOptions, checks: &[String], withdraws: bool) -> Done {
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
    done.map(|()| ExitCode::SUCCESS)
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
    let done = ExitCode::SUCCESS;
    match request {
        Request::Deploy(request) => ended("deploy", deploy_main(request)),
        Request::Signal { state, runs, json } => ended("show signal", show_signal(&state, runs, json)),
        Request::GuideDocs => {
            println!("{}", provable_cli::help::guide_docs());
            done
        }
        Request::Status { folders, cache, json } => show_status(&folders, cache, json),
        Request::Taken { input, folders, json } => show_taken(&input, &folders, json),
        Request::SampleReport { state, check, run } => {
            say_sample(provable_cli::sample::report(&state, &check, run.as_deref()))
        }
        Request::SampleThere { machine, words } => sample_there(&machine, &words),
        Request::Sample(asked) => say_sample(provable_cli::sample::sample(&asked)),
        Request::HintSend(to) => hint_send(&to),
        Request::HintDrain => hint_drain(),
        Request::ServiceReturn { name, holding } => service_return(&name, holding),
        Request::Service(request) => ended("machine service", service(request)),
        Request::Mark {
            what,
            marks,
            planted,
            files,
        } => ended("mark", mark(&what, marks, planted, files)),
        Request::Gate(turn) => ended("gate", gate_turn(&turn)),
        Request::Answer(proves) => ended("machine answer", machine_answer(&proves)),
        Request::Turn(asked, command) => ended("machine turn", machine_turn(&asked, &command)),
        Request::AuthorityWith { name, routes, command } => {
            ended("authority", authority_with(&name, routes.as_deref(), &command))
        }
        Request::AuthorityGit { name, routes, asked } => ended(
            "authority git",
            machine_routes(routes.as_deref())
                .and_then(|routes| provable_cli::channel::sign_for_git(&routes, &name, &asked))
                .map(|code| ExitCode::from(u8::try_from(code).unwrap_or(1))),
        ),
        Request::AuthoritySync {
            flake,
            routes,
            machine,
            keys_only,
        } => ended(
            "authority sync",
            authority_sync(&flake, routes.as_deref(), &machine, keys_only),
        ),
        Request::AuthorityEndorse {
            flake,
            routes,
            name,
            by,
        } => ended(
            "authority endorse",
            provable_cli::authorities::endorse(&flake, &name, &by, routes.as_deref()).map(|()| {
                println!(
                    "provable authority endorse: {name} endorsed by {by} in {}",
                    flake.join(provable_cli::authorities::LOCK).display()
                );
                done
            }),
        ),
        Request::AuthorityJwk { name, routes } => ended(
            "authority jwk",
            machine_routes(routes.as_deref())
                .and_then(|routes| routes.public_key(&name))
                .and_then(|public| provable_trust::vault::jwk(&public))
                .map(|key| {
                    println!("{}", serde_json::json!({ "keys": [key] }));
                    done
                }),
        ),
        Request::AuthorityAudit {
            routes,
            flake,
            state,
            check,
        } => ended(
            "authority audit",
            authority_audit(routes.as_deref(), &flake, state).map(|replaceable| zero_if(!check || replaceable == 0)),
        ),
        Request::Authority {
            make_key,
            algorithm,
            presence,
            helper,
            out,
        } => ended(
            "authority",
            authority(make_key, algorithm.as_deref(), presence, helper, &out).map(|()| done),
        ),
        Request::Check(options, target, then_recheck, observer, given) => {
            ended("prove", prove(options, target, then_recheck, observer, &given))
        }
        Request::Due(options) => ended("prove --due", prove_due(options)),
        Request::Recheck(options, budget, observer) => {
            ended("prove --recheck", prove_recheck(options, budget, observer))
        }
        Request::Build(options) => ended(
            "prove --builds",
            build(&NixCli, &options).map(|built| say_built(&built, &options.state)),
        ),
        Request::Root(asked) => ended("root", run_root(asked)),
        Request::Gc { cache, binary_cache } => {
            let store = say_collection(provable_cli::collect::look(&NixCli, &cache, true), "gc");
            let collected = binary_cache.map_or(0, |binary_cache| collect_binary_cache(&cache, &binary_cache));
            ExitCode::from(store.max(collected))
        }
        Request::Change(asked) => ended("show change", show_change(asked)),
        Request::Converge {
            cache,
            machines,
            hints,
            wait,
            json,
        } => ended("converge", converge(cache, machines, hints, wait, json)),
        Request::Costs {
            check: Some(check),
            state,
            runs,
            json,
        } => {
            let costs = provable_cli::costs::of_check(&state, runs, &check);
            say(json, &costs, || provable_cli::costs::check_said(&costs, &state));
            done
        }
        Request::Costs { state, runs, json, .. } => {
            let costs = provable_cli::costs::costs(&state, runs);
            say(json, &costs, || provable_cli::costs::said(&costs, &state));
            done
        }
        Request::Keys { state, runs, json } => {
            let keys = provable_cli::keys::keys(&state, runs);
            say(json, &keys, || provable_cli::keys::said(&keys, &state));
            done
        }
        Request::Evidence(options, lean, json) => ended("show evidence", show_evidence(&options, lean, json)),
        Request::Ask(options, checks, withdraws) => ended("ask", say_asked(&options, &checks, withdraws)),
        Request::Outstanding(options) => ended("show due", show_due(&options)),
        Request::Taking(options, waits, request) => ended("admit", say_taking(&options, waits, request.as_deref())),
        // A machine that was asked judges its part, and publishes nothing.
        Request::Judge(options, request) => ended(
            "admit",
            match &request {
                None => gate(&NixCli, &options),
                Some(request) => provable_cli::gate::judge(&NixCli, &options, Some(request), Default::default()),
            }
            .map(|report| say_gated(&report, &options.state)),
        ),
        Request::Take(taking, options) => ended("take", take(&taking, options)),
        Request::Landed(looking, options) => ended("admit --due", admit_due(&looking, options)),
        Request::Admit(options, then_recheck, attempt) => ended("admit", admit(options, then_recheck, attempt)),
        Request::Attempt {
            flake,
            state,
            target,
            name,
            json,
        } => ended(
            "show attempt",
            show_attempt(&flake, &state, &target, name.as_deref(), json),
        ),
        Request::Run(options) => ended("run", run_check(&options)),
        Request::Update(options, only) => ended("update", update_files(&options, &only)),
        Request::ShellEnv {
            attribute,
            cache,
            format,
            within,
            ..
        } if !within.is_empty() => ended("shell-env", shell_prompt(&within, attribute.as_deref(), &cache, format)),
        Request::ShellEnv {
            flake,
            attribute,
            cache,
            format,
            deferred,
            ..
        } => ended(
            "shell-env",
            shell_lines(&flake, attribute.as_deref(), &cache, format, deferred),
        ),
        Request::ShellHook { shell, within, cache } => ended("shell-hook", shell_hook(shell, &within, &cache)),
        Request::Shell {
            flake,
            attribute,
            cache,
            command,
        } => ended("shell", shell(&flake, attribute.as_deref(), &cache, command)),
    }
}

fn show_signal(state: &Path, runs: usize, json: bool) -> Done {
    let (signals, unread) = provable_cli::signal::runs(state, runs)?;
    let report = provable_cli::signal::json(state, &signals, &unread);
    say(json, &report, || vec![provable_cli::signal::said(&report)]);
    Ok(ExitCode::SUCCESS)
}

fn show_status(folders: &[PathBuf], cache: Option<PathBuf>, json: bool) -> ExitCode {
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

fn show_taken(input: &str, folders: &[PathBuf], json: bool) -> ExitCode {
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

fn say_sample(found: Result<serde_json::Value, String>) -> ExitCode {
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

fn sample_there(machine: &str, words: &[String]) -> ExitCode {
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

fn hint_send(to: &[String]) -> ExitCode {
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

fn hint_drain() -> ExitCode {
    match provable_cli::hint::drain_standard_input() {
        0 => {}
        1 => println!("provable machine hint: told to look"),
        hints => println!("provable machine hint: told to look, {hints} times"),
    }
    ExitCode::SUCCESS
}

/// Nothing on standard output, which may be the turn's file; and whoever would read
/// standard error may be gone, which is no reason to stop.
fn service_return(name: &str, holding: bool) -> ExitCode {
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

fn service(asked: ServiceAsked) -> Done {
    use provable_effect::service::{Agent, Did, Hands, Launchctl, remove, restart, restarting};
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
                false => restarting(&label, "provable machine service", change)?,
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
                            outside => format!(", after ending process {outside:?}, which ran it outside its agent"),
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
        } => provable_effect::service::stop(&Launchctl, &own(domain), &label, program.as_deref(), within, &hands).map(
            |outside| match outside.as_slice() {
                [] => format!("{label}: stopped"),
                outside => {
                    format!("{label}: stopped, and process {outside:?}, which ran it outside its agent, ended")
                }
            },
        ),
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
            false => format!("{label}: nothing to take away: launchd did not have it, and no property list was there"),
        }),
    };
    match outcome {
        Ok(said) => {
            println!("provable machine service: {said}");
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

fn mark(what: &str, marks: PathBuf, planted: Option<String>, files: Vec<PathBuf>) -> Done {
    use provable_cli::marks;
    let short = |marker: &str| marker.chars().take(12).collect::<String>();
    let done = match what {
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
            let named: Vec<(String, &PathBuf)> = files.iter().map(|file| (file.display().to_string(), file)).collect();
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
    done.map(ExitCode::from)
}

/// One turn of the repository's gate, each part by its own command and in this order: a
/// take may move the branch, which the admissions then judge. A part that could not be done
/// does not stop the rest: each says what it found, and the turn ends as the worst of them
/// did.
fn gate_turn(turn: &GateTurn) -> Done {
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

fn machine_answer(proves: &provable_cli::answer::Proves) -> Done {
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

fn machine_turn(asked: &provable_cli::turn::Asked, command: &[String]) -> Done {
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

fn authority_sync(flake: &Path, routes: Option<&str>, machine: &str, keys_only: bool) -> Done {
    let reference = NixCli.resolve(flake)?.reference;
    let declared = provable_cli::authorities::declared(&NixCli, &reference)?;
    let routes = machine_routes(routes)?;
    let synced = match keys_only {
        true => provable_cli::authorities::make_keys(flake, &declared, machine, &routes),
        false => provable_cli::authorities::sync(flake, &declared, machine, &routes),
    }?;
    for one in &synced {
        println!(
            "provable authority sync: {} {}: {}",
            one.authority, one.what, one.public
        );
    }
    Ok(zero_if(synced.iter().all(|one| one.what != "differs")))
}

fn prove(
    mut options: Options,
    target: Option<String>,
    then_recheck: bool,
    observer: Option<Observer>,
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
        Some(offered) => provable_cli::check::check_required(&NixCli, &options, offered, observer.as_ref(), None),
        None if !given.is_empty() => provable_cli::check::check_given(&NixCli, &options, given, observer.as_ref()),
        None => provable_cli::check::check_observed(&NixCli, &options, observer.as_ref()),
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

fn prove_due(mut options: Options) -> Done {
    options.interrupted = interrupts()?;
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

/// The target a change is read of when none is said: the one judged here, or published by a
/// remote.
fn only_target(state: &Path, channels: &[provable_cli::change::Published]) -> Result<String, String> {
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
fn show_change(asked: ChangeAsked) -> Done {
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

fn converge(cache: Option<PathBuf>, machines: Vec<String>, hints: Vec<String>, wait: u64, json: bool) -> Done {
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

fn show_evidence(options: &provable_cli::evidence::Options, lean: Option<PathBuf>, json: bool) -> Done {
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

fn show_due(options: &GateOptions) -> Done {
    use provable_cli::outstanding::{outstanding, passed, said};
    let outstanding = outstanding(&NixCli, options)?;
    for line in said(&options.target, &outstanding) {
        println!("{line}");
    }
    Ok(passed(&outstanding).map_or(ExitCode::from(2), zero_if))
}

/// Say, for the gate that asked, that this machine took its request, or has it and waits.
fn say_taking(options: &GateOptions, waits: Option<String>, request: Option<&str>) -> Done {
    let (told, what) = match &waits {
        None => (
            provable_cli::gate::taking(&NixCli, options, request),
            "took the request",
        ),
        Some(on) => (
            provable_cli::gate::waiting(&NixCli, options, request, on),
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

fn prove_recheck(mut options: Options, budget: std::time::Duration, observer: Option<Observer>) -> Done {
    options.interrupted = interrupts()?;
    let done = provable_cli::recheck::run(&NixCli, &options, budget, observer.as_ref(), &mut |report| {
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

/// Say what one step of an admission came to, as it ends.
fn say_step(step: Step, state: &Path) {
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
fn move_with_input(checkout: &Path, words: &[String], commit: &str) -> Result<(), String> {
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

fn take(taking: &provable_cli::take::TakeOptions, mut options: AdmitOptions) -> Done {
    use provable_cli::take::{TakeEnded, Took};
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
        let onto = provable_cli::nix::Land {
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
                before.from,
                before.commit,
                before.at,
                before.branch,
                before.branch_at,
                before.ended.name(),
                before.said,
                before.branch
            );
            Ok(ExitCode::from(1))
        }
        Took::Tried(record) => {
            println!("provable take: {}: {}", record.ended.name(), record.said);
            // What it brought, one commit that claims something to a line.
            for line in record.span.iter().flat_map(|span| span.said()) {
                println!("  {line}");
            }
            if let Some(why) = &record.span_unread {
                println!("  what it brings could not be read: {why}");
            }
            // The input's repository, where one here admitted the commit, is told.
            for told in provable_cli::take::tell_input(&options.cache.root, &taking.flake, &taking.channel, &record) {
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
            Ok(zero_if(matches!(record.ended, TakeEnded::Admitted { .. })))
        }
    }
}

fn admit_due(looking: &provable_cli::landed::Options, mut options: AdmitOptions) -> Done {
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

fn admit(mut options: AdmitOptions, then_recheck: bool, attempt: Option<String>) -> Done {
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
    let ended = ended?;
    match ended.came {
        Came::Admitted => Ok(ExitCode::SUCCESS),
        Came::Interrupted => Ok(ExitCode::from(130)),
        Came::Error => Err(ended.said),
        _ => {
            println!("provable admit: {}", ended.said);
            Ok(ExitCode::from(1))
        }
    }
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

fn run_check(options: &provable_cli::run::RunOptions) -> Done {
    warn_if_stale(&NixCli);
    let prepared = prepare_run(&NixCli, options)?;
    eprintln!(
        "provable run: {} in {} (scratch {}, kept until its next run)",
        options.check,
        prepared.directory.display(),
        prepared.scratch.display()
    );
    let status = start(&prepared).map_err(|error| format!("{} could not be started: {error}", prepared.program))?;
    eprintln!(
        "provable run: {status}; scratch kept until its next run at {}",
        prepared.scratch.display()
    );
    Ok(status_of(status))
}

fn update_files(options: &provable_cli::run::RunOptions, only: &[String]) -> Done {
    warn_if_stale(&NixCli);
    for check in &update(&NixCli, options, only)? {
        for (path, written) in &check.files {
            let what = if *written { "written" } else { "already up to date" };
            println!("provable update: {}: {path} {what}", check.check);
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// A prompt: where the session is decides the project, and a shell that cannot be loaded is
/// said, never a reason for the prompt to fail.
fn shell_prompt(within: &[PathBuf], attribute: Option<&str>, cache: &Path, format: Option<Format>) -> Done {
    say_command_used(cache);
    let here = std::env::current_dir().map_err(|error| format!("the current directory: {error}"))?;
    let format = format.unwrap_or(Format::Posix);
    let prompt = hook::prompt(&NixCli, &here, within, attribute, cache, format, &|name| {
        std::env::var(name).ok()
    });
    if let Some(said) = prompt.said {
        eprintln!("{said}");
    }
    print!("{}", prompt.evaluate);
    Ok(ExitCode::SUCCESS)
}

fn shell_lines(flake: &Path, attribute: Option<&str>, cache: &Path, format: Option<Format>, deferred: bool) -> Done {
    let lines = if deferred {
        hook::deferred(&NixCli, &this_program()?, flake, attribute, cache)?
    } else {
        say_command_used(cache);
        match format {
            None => shell_env(&NixCli, flake, attribute, cache)?,
            Some(format) => {
                let session = session(&NixCli, flake, attribute, cache)?;
                hook::exports(&session, format, |name| std::env::var(name).ok())
            }
        }
    };
    print!("{lines}");
    Ok(ExitCode::SUCCESS)
}

fn shell_hook(shell: hook::Shell, within: &[PathBuf], cache: &Path) -> Done {
    let provable = this_program()?;
    let mut folders = vec![];
    for dir in within {
        folders.push(dir.canonicalize().map_err(|e| format!("{}: {e}", dir.display()))?);
    }
    let attribute = provable_cli::run::default_shell(&NixCli.system()?);
    hook::hold_command(&NixCli, &provable, cache)?;
    print!("{}", hook::script(shell, &provable, &folders, &attribute, cache));
    Ok(ExitCode::SUCCESS)
}

fn shell(flake: &Path, attribute: Option<&str>, cache: &Path, mut command: Vec<String>) -> Done {
    let session = session(&NixCli, flake, attribute, cache)?;
    if command.is_empty() {
        // The caller's own interactive shell, as the system names it.
        let own = std::env::var("SHELL").ok().filter(|shell| !shell.is_empty());
        command.push(own.unwrap_or("/bin/sh".into()));
    }
    start_session(&session, &command)
        .map(status_of)
        .map_err(|error| format!("{} could not be started: {error}", command[0]))
}

/// Mark this `provable` used by the session that called it. A mark that cannot be made is
/// said and stops nothing: the command still gets its shell.
fn say_command_used(cache: &std::path::Path) {
    let marked = this_program().and_then(|provable| hook::command_used(&NixCli, &provable, cache));
    if let Err(error) = marked {
        eprintln!("provable shell-env: this provable could not be marked used: {error}");
    }
}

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

/// Call the deployment's verify command, say what it answered, and return whether the deployed
/// path is verified. `asked`: say also why nothing was verified. The agent's output is its log:
/// there only what changed.
fn verify_and_say(root: &Path, name: &str, agent: bool, asked: bool) -> Result<bool, String> {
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

fn deploy_main(request: DeployRequest) -> Done {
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
