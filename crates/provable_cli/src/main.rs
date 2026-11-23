//! `provable`: the command.
//!
//! ```text
//! provable check [--flake DIR] [--state DIR] [CHECK ...]
//! ```
//!
//! Exit status: 0 when every check Succeeded or was Reused, 1 when any did not, 2 when the
//! checks could not be run at all.

use provable_cli::check::{Options, Report, check};
use provable_cli::nix::NixCli;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: provable check [--flake DIR] [--state DIR] [CHECK ...]";

fn parse(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    match args.next().as_deref() {
        Some("check") => {}
        Some("-h" | "--help") | None => return Err(USAGE.into()),
        Some(other) => return Err(format!("unknown command {other:?}\n{USAGE}")),
    }
    let (mut flake, mut state, mut only) = (PathBuf::from("."), None, vec![]);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--flake" => flake = args.next().ok_or("--flake needs a directory")?.into(),
            "--state" => state = Some(PathBuf::from(args.next().ok_or("--state needs a directory")?)),
            "-h" | "--help" => return Err(USAGE.into()),
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag:?}\n{USAGE}")),
            name => only.push(name.to_owned()),
        }
    }
    let state = state.unwrap_or_else(|| flake.join(".provable"));
    Ok(Options { flake, state, only })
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

fn main() -> ExitCode {
    let options = match parse(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    match check(&NixCli, &options) {
        Ok(report) => {
            print(&report);
            if report.all_passed() {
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
