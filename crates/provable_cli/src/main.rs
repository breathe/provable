//! `provable`: the command.
//!
//! ```text
//! provable check [--flake DIR] [--state DIR] [--cache DIR] [--cache-budget SIZE] [CHECK ...]
//! provable run [--flake DIR] [--cache DIR] CHECK [-- COMMAND ...]
//! provable shell-env [--flake DIR] [--cache DIR] [SHELL]
//! ```
//!
//! `check` exits 0 when every check Succeeded or was Reused, 1 when any did not, 2 when the
//! checks could not be run at all, 130 when it was interrupted. `run` exits with the command's status, or 2 when it could
//! not start. `shell-env` exits 0, or 2 when the shell cannot be used.

use provable_cli::cache::{CacheConfig, DEFAULT_BUDGET};
use provable_cli::check::{Options, Report, check};
use provable_cli::nix::{Nix, NixCli};
use provable_cli::run::{RunOptions, SHELL_VARIABLE, prepare_run, shell_env, stale_shell, start};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: provable check [--flake DIR] [--state DIR] [--cache DIR] [--cache-budget SIZE] [CHECK ...]
       provable run [--flake DIR] [--cache DIR] CHECK [-- COMMAND ...]
       provable shell-env [--flake DIR] [--cache DIR] [SHELL]
       provable --help";

enum Request {
    Check(Options),
    Run(RunOptions),
    ShellEnv {
        flake: PathBuf,
        attribute: Option<String>,
        cache: PathBuf,
    },
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Request, String> {
    let command = match args.next() {
        Some(c) if matches!(c.as_str(), "check" | "run" | "shell-env") => c,
        Some(c) if c == "-h" || c == "--help" => return Err(USAGE.into()),
        None => return Err(USAGE.into()),
        Some(other) => return Err(format!("unknown command {other:?}\n{USAGE}")),
    };
    let (mut flake, mut state, mut words, mut rest) = (PathBuf::from("."), None, vec![], vec![]);
    let (mut cache_root, mut budget) = (None, DEFAULT_BUDGET);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--flake" => flake = args.next().ok_or("--flake needs a directory")?.into(),
            "--state" if command == "check" => {
                state = Some(PathBuf::from(args.next().ok_or("--state needs a directory")?))
            }
            "--cache" => cache_root = Some(PathBuf::from(args.next().ok_or("--cache needs a directory")?)),
            "--cache-budget" if command == "check" => {
                budget = size(&args.next().ok_or("--cache-budget needs a size")?)?
            }
            "--" if command == "run" => {
                rest = args.by_ref().collect();
                if rest.is_empty() {
                    return Err(format!("-- needs a command\n{USAGE}"));
                }
            }
            "-h" | "--help" => return Err(USAGE.into()),
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag:?}\n{USAGE}")),
            word => words.push(word.to_owned()),
        }
    }
    let cache = match cache_root.or_else(CacheConfig::default_root) {
        Some(root) => CacheConfig { root, budget },
        None => return Err("no cache folder: set HOME or XDG_CACHE_HOME, or pass --cache".into()),
    };
    match command.as_str() {
        "check" => {
            let state = state.unwrap_or_else(|| flake.join(".provable"));
            Ok(Request::Check(Options {
                flake,
                state,
                only: words,
                cache,
                interrupted: Default::default(),
            }))
        }
        "run" => match <[String; 1]>::try_from(words) {
            Ok([check]) => Ok(Request::Run(RunOptions {
                flake,
                check,
                command: rest,
                cache,
            })),
            Err(_) => Err(format!("provable run takes one check\n{USAGE}")),
        },
        _ if words.len() > 1 => Err(format!("provable shell-env takes at most one shell\n{USAGE}")),
        _ => Ok(Request::ShellEnv {
            flake,
            attribute: words.pop(),
            cache: cache.root,
        }),
    }
}

/// A size in bytes, with an optional K, M, G or T suffix (powers of 1024).
fn size(text: &str) -> Result<u64, String> {
    let (digits, shift) = match text.char_indices().last() {
        Some((i, 'K')) => (&text[..i], 10),
        Some((i, 'M')) => (&text[..i], 20),
        Some((i, 'G')) => (&text[..i], 30),
        Some((i, 'T')) => (&text[..i], 40),
        _ => (text, 0),
    };
    digits
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(1 << shift))
        .ok_or(format!(
            "{text:?} is not a size; give bytes, or a number with K, M, G or T"
        ))
}

fn print(report: &Report) {
    println!(
        "provable check: {} checks on {}, run {}",
        report.outcomes.len(),
        report.system,
        report.run
    );
    let width = report.outcomes.iter().map(|o| o.name.len()).max().unwrap_or(0);
    for outcome in &report.outcomes {
        let record = &outcome.record;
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
        }
    }
    println!("records: {}", report.run_dir.display());
}

/// Warn, on standard error, when the session's shell is not the flake's current one.
fn warn_if_stale(nix: &dyn Nix) {
    let loaded = std::env::var(SHELL_VARIABLE).ok();
    if let Some(warning) = stale_shell(nix, loaded.as_deref()) {
        eprintln!("provable: warning: {warning}");
    }
}

fn main() -> ExitCode {
    let request = match parse(std::env::args().skip(1)) {
        Ok(request) => request,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    match request {
        Request::Check(mut options) => {
            warn_if_stale(&NixCli);
            // From here an interrupt stops the running check's processes and ends the run
            // with records, rather than ending provable where it stands.
            options.interrupted = match provable_supervise::interrupt_flag() {
                Ok(flag) => flag,
                Err(error) => {
                    eprintln!("provable check: interrupts cannot be caught: {error}");
                    return ExitCode::from(2);
                }
            };
            match check(&NixCli, &options) {
                Ok(report) => {
                    print(&report);
                    if report.interrupted {
                        ExitCode::from(130)
                    } else if report.all_passed() {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::from(1)
                    }
                }
                Err(message) => {
                    eprintln!("provable check: {message}");
                    ExitCode::from(2)
                }
            }
        }
        Request::Run(options) => {
            warn_if_stale(&NixCli);
            let prepared = match prepare_run(&NixCli, &options) {
                Ok(prepared) => prepared,
                Err(message) => {
                    eprintln!("provable run: {message}");
                    return ExitCode::from(2);
                }
            };
            eprintln!(
                "provable run: {} in {} (scratch {}, kept)",
                options.check,
                prepared.directory.display(),
                prepared.scratch.display()
            );
            match start(&prepared) {
                Ok(status) => {
                    eprintln!("provable run: {status}; scratch kept at {}", prepared.scratch.display());
                    // A signal has no exit code; 128 + its number is what a shell reports.
                    use std::os::unix::process::ExitStatusExt;
                    let code = status.code().or(status.signal().map(|s| 128 + s)).unwrap_or(1);
                    ExitCode::from(u8::try_from(code).unwrap_or(1))
                }
                Err(error) => {
                    eprintln!("provable run: {} could not be started: {error}", prepared.program);
                    ExitCode::from(2)
                }
            }
        }
        Request::ShellEnv {
            flake,
            attribute,
            cache,
        } => match shell_env(&NixCli, &flake, attribute.as_deref(), &cache) {
            Ok((lines, unrooted)) => {
                if let Some(why) = unrooted {
                    eprintln!("provable shell-env: warning: the shell is not held from garbage collection: {why}");
                }
                print!("{lines}");
                ExitCode::SUCCESS
            }
            Err(message) => {
                eprintln!("provable shell-env: {message}");
                ExitCode::from(2)
            }
        },
    }
}
