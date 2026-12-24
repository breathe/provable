//! `provable`: the command. What was typed is read into a `Request` (asked.rs), and each
//! request is carried out with the library by the module named for it (command/).

use provable_cli::asked::{Request, USAGE};
use provable_cli::build::build;
use provable_cli::deploy::machine_routes;
use provable_cli::gate::gate;
use provable_cli::nix::{Nix, NixCli};
use provable_cli::run::{SHELL_VARIABLE, stale_shell};
use provable_cli::{eprintln, println};
use std::path::PathBuf;
use std::process::ExitCode;

/// What carries out each command, and says what came of it.
mod command {
    pub mod admit;
    pub mod authority;
    pub mod collect;
    pub mod deploy;
    pub mod machine;
    pub mod mark;
    pub mod prove;
    pub mod root;
    pub mod shell;
    pub mod show;
}
use command::{admit, authority, collect, deploy, machine, mark, prove, root, shell, show};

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

/// Warn, on standard error, when the session's shell is not the flake's current one.
fn warn_if_stale(nix: &dyn Nix) {
    let loaded = std::env::var(SHELL_VARIABLE).ok();
    if let Some(warning) = stale_shell(nix, loaded.as_deref()) {
        eprintln!("provable: warning: {warning}");
    }
}

/// Who asks, when it is not said: the person whose session this is.
fn or_user(by: Option<String>) -> String {
    by.or_else(|| std::env::var("USER").ok())
        .unwrap_or_else(|| "someone".into())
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
        Request::Deploy(request) => ended("deploy", deploy::deploy(request)),
        Request::Signal { state, runs, json } => ended("show signal", show::show_signal(&state, runs, json)),
        Request::GuideDocs => {
            println!("{}", provable_cli::help::guide_docs());
            done
        }
        Request::Status { folders, cache, json } => show::show_status(&folders, cache, json),
        Request::Taken { input, folders, json } => show::show_taken(&input, &folders, json),
        Request::SampleReport { state, check, run } => {
            show::say_sample(provable_cli::sample::report(&state, &check, run.as_deref()))
        }
        Request::SampleThere { machine, words } => show::sample_there(&machine, &words),
        Request::Sample(asked) => show::say_sample(provable_cli::sample::sample(&asked)),
        Request::HintSend(to) => machine::hint_send(&to),
        Request::HintDrain => machine::hint_drain(),
        Request::ServiceReturn { name, holding } => machine::service_return(&name, holding),
        Request::Service(request) => ended("machine service", machine::service(request)),
        Request::Mark {
            what,
            marks,
            planted,
            files,
        } => ended("mark", mark::mark(&what, marks, planted, files)),
        Request::Gate(turn) => ended("gate", admit::gate_turn(&turn)),
        Request::Answer(proves) => ended("machine answer", machine::machine_answer(&proves)),
        Request::Turn(asked, command) => ended("machine turn", machine::machine_turn(&asked, &command)),
        Request::AuthorityWith { name, routes, command } => ended(
            "authority",
            authority::authority_with(&name, routes.as_deref(), &command),
        ),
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
            authority::authority_sync(&flake, routes.as_deref(), &machine, keys_only),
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
            authority::authority_audit(routes.as_deref(), &flake, state)
                .map(|replaceable| zero_if(!check || replaceable == 0)),
        ),
        Request::Authority {
            make_key,
            algorithm,
            presence,
            helper,
            out,
        } => ended(
            "authority",
            authority::authority(make_key, algorithm.as_deref(), presence, helper, &out).map(|()| done),
        ),
        Request::Check(options, target, then_recheck, observer, given) => {
            ended("prove", prove::prove(options, target, then_recheck, observer, &given))
        }
        Request::Due(options) => ended("prove --due", prove::prove_due(options)),
        Request::Recheck(options, budget, observer) => {
            ended("prove --recheck", prove::prove_recheck(options, budget, observer))
        }
        Request::Build(options) => ended(
            "prove --builds",
            build(&NixCli, &options).map(|built| prove::say_built(&built, &options.state)),
        ),
        Request::Root(asked) => ended("root", root::run_root(asked)),
        Request::Gc { cache, binary_cache } => {
            let store = collect::say_collection(provable_cli::collect::look(&NixCli, &cache, true), "gc");
            let collected = binary_cache.map_or(0, |binary_cache| collect::collect_binary_cache(&cache, &binary_cache));
            ExitCode::from(store.max(collected))
        }
        Request::Change(asked) => ended("show change", show::show_change(asked)),
        Request::Converge {
            cache,
            machines,
            hints,
            wait,
            json,
        } => ended("converge", show::converge(cache, machines, hints, wait, json)),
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
        Request::Evidence(options, lean, json) => ended("show evidence", show::show_evidence(&options, lean, json)),
        Request::Ask(options, checks, withdraws) => ended("ask", admit::say_asked(&options, &checks, withdraws)),
        Request::Outstanding(options) => ended("show due", show::show_due(&options)),
        Request::Taking(options, waits, request) => {
            ended("admit", admit::say_taking(&options, waits, request.as_deref()))
        }
        // A machine that was asked judges its part, and publishes nothing.
        Request::Judge(options, request) => ended(
            "admit",
            match &request {
                None => gate(&NixCli, &options),
                Some(request) => provable_cli::gate::judge(&NixCli, &options, Some(request), Default::default()),
            }
            .map(|report| admit::say_gated(&report, &options.state)),
        ),
        Request::Take(taking, options) => ended("take", admit::take(&taking, options)),
        Request::Landed(looking, options) => ended("admit --due", admit::admit_due(&looking, options)),
        Request::Admit(options, then_recheck, attempt) => ended("admit", admit::admit(options, then_recheck, attempt)),
        Request::Attempt {
            flake,
            state,
            target,
            name,
            json,
        } => ended(
            "show attempt",
            show::show_attempt(&flake, &state, &target, name.as_deref(), json),
        ),
        Request::Run(options) => ended("run", shell::run_check(&options)),
        Request::Update(options, only) => ended("update", shell::update_files(&options, &only)),
        Request::ShellEnv {
            attribute,
            cache,
            format,
            within,
            ..
        } if !within.is_empty() => ended(
            "shell-env",
            shell::shell_prompt(&within, attribute.as_deref(), &cache, format),
        ),
        Request::ShellEnv {
            flake,
            attribute,
            cache,
            format,
            deferred,
            ..
        } => ended(
            "shell-env",
            shell::shell_lines(&flake, attribute.as_deref(), &cache, format, deferred),
        ),
        Request::ShellHook { shell, within, cache } => ended("shell-hook", shell::shell_hook(shell, &within, &cache)),
        Request::Shell {
            flake,
            attribute,
            cache,
            command,
        } => ended("shell", shell::shell(&flake, attribute.as_deref(), &cache, command)),
    }
}
