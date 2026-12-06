//! `provable-event KIND [NAME=TEXT | NAME:=JSON] ...`: send one event on the channel this
//! was given, for a script that has words and no types. `NAME=TEXT` is that text, whatever
//! it looks like; `NAME:=JSON` is a JSON value. With no channel it does nothing. It ends
//! with 0 when the event was sent or there is no channel, 2 when it could not be made from
//! the words or the channel could not be added to.

use std::process::ExitCode;

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    match provable_event_tools::send(&words) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("provable-event: {why}");
            ExitCode::from(2)
        }
    }
}
