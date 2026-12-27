//! The lines an observer writes: one JSON object to a line, as a run that asked for an
//! observer reads them.
//!
//! - first, who observes: `{"kind":"observer","name","version","ready":true,"covers":[…],
//!   "follows":[…]}`, or `"ready":false` with `"why"` and nothing after it;
//! - `{"kind":"fork","at_ms","pid","ppid"}`, `{"kind":"exec","at_ms","pid","path"}`,
//!   `{"kind":"exit","at_ms","pid"}`;
//! - `{"kind":"open","at_ms","pid","path","mode"}`, with `"ok":false` and `"errno"` for an
//!   open that failed and `"resolved":false` for a path that is not whole;
//! - `{"kind":"look","at_ms","pid","path"}` for a file asked about and not opened, with the
//!   same three; a path that was not there is the name as it was asked for, and says so
//!   (`"as_asked":true`), as the path of an open that failed does. Either with
//!   `"as_asked":true` and no `"ok":false` was asked for, and the kernel did not say how that
//!   came out;
//! - `{"kind":"usage","at_ms","over_ms",…}` for a watch that asked what the tree uses
//!   ([`usage`]);
//! - `{"kind":"lost","at_ms","from_ms","records"}` when records were dropped, by the kernel
//!   or because the run was too far behind in reading, at some time between the two;
//! - `{"kind":"mark","at_ms"}` when everything before that time has been written;
//! - `{"kind":"expiring","at_ms","in_s"}` when it will stop of its own accord soon;
//! - last, `{"kind":"observed","from_ms","to_ms","events","lost","ended"}`.
//!
//! A line is written whole into a buffer, with its end.

use std::fmt::Write as _;

/// The kinds of event written.
pub const COVERS: [&str; 5] = ["fork", "exec", "exit", "open", "look"];
/// Which processes are followed: those that descend from the one named.
pub const FOLLOWS: [&str; 1] = ["descendants"];
/// The kind written besides, for a watch that was asked what the tree uses.
pub const USAGE: &str = "usage";

/// `text` as a JSON string, with its quotes.
fn quoted(line: &mut String, text: &str) {
    line.push('"');
    for character in text.chars() {
        match character {
            '"' => line.push_str("\\\""),
            '\\' => line.push_str("\\\\"),
            '\n' => line.push_str("\\n"),
            '\r' => line.push_str("\\r"),
            '\t' => line.push_str("\\t"),
            character if (character as u32) < 0x20 => {
                let _ = write!(line, "\\u{:04x}", character as u32);
            }
            character => line.push(character),
        }
    }
    line.push('"');
}

fn list(line: &mut String, words: &[&str]) {
    line.push('[');
    for (at, word) in words.iter().enumerate() {
        if at > 0 {
            line.push(',');
        }
        quoted(line, word);
    }
    line.push(']');
}

fn begin(kind: &str, at_ms: i64) -> String {
    format!("{{\"kind\":\"{kind}\",\"at_ms\":{at_ms}")
}

fn end(out: &mut Vec<u8>, mut line: String) {
    line.push_str("}\n");
    out.extend(line.into_bytes());
}

/// The first line of an observer that watches, of the version `version`. `usage`, for a
/// watch that was asked what the tree uses: how often it says, how the tree's energy is
/// reckoned, and whether what it sends and receives is counted.
pub fn ready(out: &mut Vec<u8>, version: &str, usage: Option<(u64, &str, bool)>) {
    let mut line = String::from("{\"kind\":\"observer\",\"name\":");
    quoted(&mut line, crate::NAME);
    line.push_str(",\"version\":");
    quoted(&mut line, version);
    line.push_str(",\"ready\":true,\"covers\":");
    let mut covers = COVERS.to_vec();
    if usage.is_some() {
        covers.push(USAGE);
    }
    list(&mut line, &covers);
    line.push_str(",\"follows\":");
    list(&mut line, &FOLLOWS);
    if let Some((every_ms, energy, network)) = usage {
        let _ = write!(line, ",\"usage\":{{\"every_ms\":{every_ms},\"energy\":");
        quoted(&mut line, energy);
        let _ = write!(line, ",\"network\":{network}}}");
    }
    end(out, line);
}

/// The only line of an observer that cannot watch, with why.
pub fn not_ready(out: &mut Vec<u8>, why: &str) {
    let mut line = String::from("{\"kind\":\"observer\",\"name\":");
    quoted(&mut line, crate::NAME);
    line.push_str(",\"ready\":false,\"why\":");
    quoted(&mut line, why);
    end(out, line);
}

pub fn fork(out: &mut Vec<u8>, at_ms: i64, pid: u32, ppid: u32) {
    let mut line = begin("fork", at_ms);
    let _ = write!(line, ",\"pid\":{pid},\"ppid\":{ppid}");
    end(out, line);
}

pub fn exec(out: &mut Vec<u8>, at_ms: i64, pid: u32, path: &[u8]) {
    let mut line = begin("exec", at_ms);
    let _ = write!(line, ",\"pid\":{pid},\"path\":");
    quoted(&mut line, &String::from_utf8_lossy(path));
    end(out, line);
}

pub fn exit(out: &mut Vec<u8>, at_ms: i64, pid: u32) {
    let mut line = begin("exit", at_ms);
    let _ = write!(line, ",\"pid\":{pid}");
    end(out, line);
}

/// Why a path is not whole, as the line says it (`"why"`).
pub mod why {
    /// The file is among another's mounts: the path is its name there, which may not be
    /// its name, or any name, among the process's own.
    pub const OTHER_MOUNTS: &str = "other_mounts";
    /// The walk from the file to the process's root did not arrive: too many folders, too
    /// many bytes, or a file that is under no root.
    pub const WALK_CUT: &str = "walk_cut";
    /// What was opened has no place under the root (a pipe, a socket): the kernel's name
    /// for it is no path.
    pub const NO_PLACE: &str = "no_place";
    /// The folder a name was asked from could not be told.
    pub const FOLDER_UNKNOWN: &str = "folder_unknown";
    /// The name that was asked for could not be read.
    pub const NO_NAME: &str = "no_name";
    /// The path is not text, and is written as near as text allows.
    pub const NOT_TEXT: &str = "not_text";
}

/// How the asking for a file came out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Came {
    /// It was opened, or was there.
    Well,
    /// It was not, for this error.
    Failed(i32),
    /// The kernel did not say.
    Unseen,
}

/// What is said of a path: the path, then `"ok":false` and the error for a file that was
/// not opened or not found, `"as_asked":true` when the path is the name as it was asked for
/// (no file was there to ask the kernel about, or it did not say, so a link along the name
/// was not followed), and `"resolved":false` with `"why"` when the path is not whole
/// (`not_whole` is why). A path that is not text is not whole, whatever was said.
fn path_said(line: &mut String, path: &[u8], came: Came, not_whole: Option<&str>) {
    let text = String::from_utf8_lossy(path);
    let not_whole = not_whole.or(matches!(text, std::borrow::Cow::Owned(_)).then_some(why::NOT_TEXT));
    let resolved = not_whole.is_none();
    line.push_str(",\"path\":");
    quoted(line, &text);
    if let Came::Failed(errno) = came {
        let _ = write!(line, ",\"ok\":false,\"errno\":{errno}");
    }
    if resolved && came != Came::Well {
        line.push_str(",\"as_asked\":true");
    }
    if let Some(why) = not_whole {
        line.push_str(",\"resolved\":false,\"why\":");
        quoted(line, why);
    }
}

/// An open: of `path`, to read or write (`mode`), with how it came out, and whose path is
/// not whole for the reason `not_whole`, when that is given.
pub fn open(out: &mut Vec<u8>, at_ms: i64, pid: u32, path: &[u8], mode: &str, came: Came, not_whole: Option<&str>) {
    let mut line = begin("open", at_ms);
    let _ = write!(line, ",\"pid\":{pid},\"mode\":");
    quoted(&mut line, mode);
    path_said(&mut line, path, came, not_whole);
    end(out, line);
}

/// A file asked about and not opened: of `path`, with how that came out.
pub fn look(out: &mut Vec<u8>, at_ms: i64, pid: u32, path: &[u8], came: Came, not_whole: Option<&str>) {
    let mut line = begin("look", at_ms);
    let _ = write!(line, ",\"pid\":{pid}");
    path_said(&mut line, path, came, not_whole);
    end(out, line);
}

/// Everything that happened before `at_ms` has been written.
pub fn mark(out: &mut Vec<u8>, at_ms: i64) {
    end(out, begin("mark", at_ms));
}

/// The kernel dropped `records` at some time from `from_ms` to `at_ms`.
pub fn lost(out: &mut Vec<u8>, from_ms: i64, at_ms: i64, records: u64) {
    let mut line = begin("lost", at_ms);
    let _ = write!(line, ",\"from_ms\":{from_ms},\"records\":{records}");
    end(out, line);
}

pub fn expiring(out: &mut Vec<u8>, at_ms: i64, in_s: u64) {
    let mut line = begin("expiring", at_ms);
    let _ = write!(line, ",\"in_s\":{in_s}");
    end(out, line);
}

/// What the tree used in the `over_ms` before `at_ms` (see `usage`): time in microseconds,
/// energy in microjoules where it is counted, each process that ran with its time, and each
/// that had bytes from another machine or gave it some, with how many of both.
pub fn usage(out: &mut Vec<u8>, at_ms: i64, over_ms: i64, used: &crate::usage::Used) {
    let mut line = begin("usage", at_ms);
    let _ = write!(
        line,
        ",\"over_ms\":{over_ms},\"cpu_us\":{},\"machine_cpu_us\":{}",
        used.cpu_us, used.machine_cpu_us
    );
    for (name, energy) in [
        ("energy_uj", used.energy_uj),
        ("cores_uj", used.cores_uj),
        ("package_uj", used.package_uj),
    ] {
        if let Some(energy) = energy {
            let _ = write!(line, ",\"{name}\":{energy}");
        }
    }
    line.push_str(",\"pids\":[");
    for (at, (process, ran)) in used.pids.iter().enumerate() {
        let _ = write!(line, "{}[{process},{ran}]", if at > 0 { "," } else { "" });
    }
    line.push(']');
    if !used.network.is_empty() {
        line.push_str(",\"network\":[");
        for (at, (process, received, sent)) in used.network.iter().enumerate() {
            let _ = write!(line, "{}[{process},{received},{sent}]", if at > 0 { "," } else { "" });
        }
        line.push(']');
    }
    end(out, line);
}

/// The last line: the time watched, how many events were written and how many records the
/// kernel dropped, and why the watch ended (`lease` when its lease closed).
pub fn observed(out: &mut Vec<u8>, from_ms: i64, to_ms: i64, events: u64, lost: u64, ended: &str) {
    let mut line = format!(
        "{{\"kind\":\"observed\",\"from_ms\":{from_ms},\"to_ms\":{to_ms},\"events\":{events},\"lost\":{lost},\"ended\":"
    );
    quoted(&mut line, ended);
    end(out, line);
}

/// The last line of a watch whose daemon was gone before it said its own: when that was
/// found, and why. How much was watched is not known, and is not said.
pub fn cut_off(out: &mut Vec<u8>, to_ms: i64, ended: &str) {
    let mut line = format!("{{\"kind\":\"observed\",\"to_ms\":{to_ms},\"ended\":");
    quoted(&mut line, ended);
    end(out, line);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn lines(out: &[u8]) -> Vec<Value> {
        std::str::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn each_line_is_the_object_a_run_reads() {
        let mut out = vec![];
        ready(&mut out, "7", None);
        fork(&mut out, 100, 10, 1);
        exec(&mut out, 101, 10, b"/nix/store/abc/bin/tool");
        open(&mut out, 102, 10, b"/etc/hosts", "r", Came::Well, None);
        open(&mut out, 103, 10, b"/etc/absent", "r", Came::Failed(2), None);
        open(&mut out, 103, 10, b"/etc/either", "r", Came::Unseen, None);
        open(&mut out, 104, 10, b"rel/name", "w", Came::Well, Some(why::WALK_CUT));
        look(&mut out, 104, 10, b"/etc/passwd", Came::Well, None);
        look(&mut out, 104, 10, b"/etc/nowhere", Came::Failed(2), None);
        look(&mut out, 104, 10, b"rel", Came::Failed(2), Some(why::FOLDER_UNKNOWN));
        mark(&mut out, 104);
        lost(&mut out, 104, 105, 3);
        exit(&mut out, 106, 10);
        expiring(&mut out, 107, 30);
        observed(&mut out, 100, 108, 6, 3, "lease");
        assert_eq!(
            lines(&out),
            [
                json!({"kind":"observer","name":"provable-collector","version":"7","ready":true,
                    "covers":["fork","exec","exit","open","look"],"follows":["descendants"]}),
                json!({"kind":"fork","at_ms":100,"pid":10,"ppid":1}),
                json!({"kind":"exec","at_ms":101,"pid":10,"path":"/nix/store/abc/bin/tool"}),
                json!({"kind":"open","at_ms":102,"pid":10,"path":"/etc/hosts","mode":"r"}),
                json!({"kind":"open","at_ms":103,"pid":10,"path":"/etc/absent","mode":"r","ok":false,"errno":2,"as_asked":true}),
                json!({"kind":"open","at_ms":103,"pid":10,"path":"/etc/either","mode":"r","as_asked":true}),
                json!({"kind":"open","at_ms":104,"pid":10,"path":"rel/name","mode":"w","resolved":false,"why":"walk_cut"}),
                json!({"kind":"look","at_ms":104,"pid":10,"path":"/etc/passwd"}),
                json!({"kind":"look","at_ms":104,"pid":10,"path":"/etc/nowhere","ok":false,"errno":2,"as_asked":true}),
                json!({"kind":"look","at_ms":104,"pid":10,"path":"rel","ok":false,"errno":2,"resolved":false,"why":"folder_unknown"}),
                json!({"kind":"mark","at_ms":104}),
                json!({"kind":"lost","from_ms":104,"at_ms":105,"records":3}),
                json!({"kind":"exit","at_ms":106,"pid":10}),
                json!({"kind":"expiring","at_ms":107,"in_s":30}),
                json!({"kind":"observed","from_ms":100,"to_ms":108,"events":6,"lost":3,"ended":"lease"}),
            ]
        );
    }

    #[test]
    fn why_it_cannot_watch_is_said_in_its_only_line() {
        let mut out = vec![];
        not_ready(&mut out, "the kernel refused the programs: \"no\"");
        assert_eq!(
            lines(&out),
            [json!({"kind":"observer","name":"provable-collector","ready":false,
                "why":"the kernel refused the programs: \"no\""})]
        );
    }

    /// Whatever bytes a path has, its line is one line of JSON, the path is read back as it
    /// was when it is text, and one that is not text is not passed off as whole.
    #[test]
    fn any_path_is_one_line_and_one_that_is_not_text_is_not_whole() {
        let mut paths: Vec<Vec<u8>> = (0u8..=255).map(|byte| vec![b'/', b'a', byte, b'b']).collect();
        paths.push("/caf\u{e9}/\u{2028}/x".as_bytes().to_vec());
        paths.push(b"/with \"quotes\" and \\ and \n".to_vec());
        for path in paths {
            let mut out = vec![];
            open(&mut out, 1, 2, &path, "r", Came::Well, None);
            assert_eq!(out.iter().filter(|byte| **byte == b'\n').count(), 1, "{path:?}");
            assert_eq!(out.last(), Some(&b'\n'));
            let line = &lines(&out)[0];
            match std::str::from_utf8(&path) {
                Ok(text) => {
                    assert_eq!(line["path"], json!(text));
                    assert_eq!(line.get("resolved"), None, "{path:?}");
                }
                Err(_) => assert_eq!(
                    (&line["resolved"], &line["why"]),
                    (&json!(false), &json!("not_text")),
                    "{path:?}"
                ),
            }
        }
    }
}
