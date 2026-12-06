//! `provable-nextest-events -- COMMAND ...`: run a cargo-nextest command told to report as
//! libtest does (`--message-format libtest-json-plus`) on its standard output, and send each
//! result as an event on the channel this was given. The events are of kinds any test
//! runner's could be (`test`, `tests`); what is nextest's is the report this reads.
//! What the command prints that is not its report is passed on. It ends with the command's
//! status, or 2 when the command could not be run.

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut arguments: Vec<String> = std::env::args().skip(1).collect();
    if arguments.first().map(String::as_str) == Some("--") {
        arguments.remove(0);
    }
    match provable_event_tools::run(&arguments) {
        Ok(status) => ExitCode::from(status),
        Err(why) => {
            eprintln!("provable-nextest-events: {why}");
            ExitCode::from(2)
        }
    }
}
