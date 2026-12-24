//! What a command left behind of why it failed: the end of its log, what the log says of a
//! network or a file it was not shown, and the tests it named.

use crate::confine::{Confinement, shows};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};

fn text(log: &Path) -> String {
    fs::read(log)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default()
}

/// The last `lines` lines of a log.
pub fn tail(log: &Path, lines: usize) -> Vec<String> {
    let text = text(log);
    let all: Vec<&str> = text.lines().collect();
    all[all.len().saturating_sub(lines)..]
        .iter()
        .map(|line| line.to_string())
        .collect()
}

/// `line` in at most `bytes`: whole, or its start and the mark `…`.
pub fn cut(line: &str, bytes: usize) -> String {
    if line.len() <= bytes {
        return line.to_owned();
    }
    let mut end = bytes - '…'.len_utf8();
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &line[..end])
}

/// Something the confinement hid from a command, which its log says it reached for: the
/// log's own line names a host or a path, and not that provable is why it was not there.
pub struct Hidden {
    /// The name of its lines among a cause's details.
    pub detail: &'static str,
    /// What the log says, after "its log says", and what a check that needs it declares.
    pub why: &'static str,
    /// The first lines that say so, three at most.
    pub lines: Vec<String>,
}

/// What a tool says when a name does not resolve or an address does not answer.
const NETWORK_FAILURES: &[&str] = &[
    "could not resolve host",
    "couldn't resolve host",
    "failed to lookup address",
    "name or service not known",
    "nodename nor servname provided",
    "temporary failure in name resolution",
    "network is unreachable",
    "couldn't connect to server",
    "failed to connect to",
    "getaddrinfo",
];

const NOT_THERE: &str = "no such file or directory";
/// What a tool says of a path it could not use: not there, when it read or started what is
/// hidden; refused, when it wrote there.
const READ_FAILURES: &[&str] = &["operation not permitted", "permission denied", NOT_THERE];

/// What the log of a command confined by `confinement` says it was not shown: a network,
/// where it was cut (`network` is whether it was asked for); else a path under `home`; else
/// another path that this machine has. A path in one of the command's `own` folders is none.
pub fn hidden(
    log: &Path,
    confinement: &Confinement,
    network: bool,
    home: Option<&Path>,
    own: &[PathBuf],
) -> Option<Hidden> {
    let text = text(log);
    let says = |line: &str, any: &[&str]| {
        let lower = line.to_lowercase();
        any.iter().any(|said| lower.contains(said))
    };
    let first = |detail, why, is: &dyn Fn(&str) -> bool| {
        let said = text.lines().filter(|line| is(line)).take(3);
        let lines: Vec<String> = said.map(|line| line.trim().chars().take(300).collect()).collect();
        (!lines.is_empty()).then_some(Hidden { detail, why, lines })
    };
    let cut = || {
        first(
            "network_refused",
            "it reached for a network, which is cut for a check that does not declare one (`network = true`)",
            &|line| says(line, NETWORK_FAILURES),
        )
    };
    let in_home = |home: &Path| {
        let home = format!("{}/", home.display());
        let own: Vec<String> = own
            .iter()
            .map(|folder| folder.canonicalize().unwrap_or_else(|_| folder.clone()))
            .map(|folder| folder.display().to_string())
            .collect();
        first(
            "home_refused",
            "it could not read a path in the home folder, of which a check reads only its own folders (what is \
             there is in no key; a check that needs the machine as it is declares `host = true`)",
            &|line| {
                says(line, READ_FAILURES)
                    && line
                        .match_indices(&home)
                        .any(|(at, _)| !own.iter().any(|folder| line[at..].starts_with(folder.as_str())))
            },
        )
    };
    let not_shown = |path: &str| {
        let path = Path::new(path);
        let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        path.parent().is_some()
            && !shows(path)
            && !["/dev", "/proc"].iter().any(|own| path.starts_with(own))
            && !own.iter().any(|own| path.starts_with(own) || resolved.starts_with(own))
            && path.exists()
    };
    let elsewhere = || {
        first(
            "not_shown",
            "it did not find a path that this machine has and a check is not shown (what is there is in no key; a \
             check that needs the machine as it is declares `host = true`)",
            &|line| {
                says(line, &[NOT_THERE])
                    && line
                        .split(|c: char| c.is_whitespace() || "'\"`‘’“”:,;()".contains(c))
                        .any(|word| word.starts_with('/') && not_shown(word))
            },
        )
    };
    let named = confinement.reads() == Some("named");
    (confinement.network(network) == Some("cut"))
        .then(cut)
        .flatten()
        .or_else(|| home.filter(|_| named).and_then(in_home))
        .or_else(|| named.then(elsewhere).flatten())
}

/// What a step's command said of its tests, for the cause of a step that did not pass: the
/// tests that failed and the ones that started and never finished, as details and as
/// words. None when it said nothing of any, or none failed and all finished.
pub fn tests(run_dir: &Path, check: &str) -> Option<(serde_json::Value, String)> {
    let said = provable_steps::events::read(&crate::events::file(run_dir, check)).ok()?;
    let tests = crate::events::tests(&said)?;
    let unfinished: Vec<&String> = tests.running.iter().map(|(test, _)| test).collect();
    if tests.failed.is_empty() && unfinished.is_empty() {
        return None;
    }
    let some = |names: &[&String]| {
        let named: Vec<&str> = names.iter().take(3).map(|name| name.as_str()).collect();
        match names.len().saturating_sub(3) {
            0 => named.join(", "),
            more => format!("{} and {more} more", named.join(", ")),
        }
    };
    let mut words = vec![];
    if !tests.failed.is_empty() {
        let failed: Vec<&String> = tests.failed.iter().collect();
        words.push(format!("{} tests failed: {}", failed.len(), some(&failed)));
    }
    if !unfinished.is_empty() {
        words.push(format!(
            "{} tests did not finish: {}",
            unfinished.len(),
            some(&unfinished)
        ));
    }
    Some((
        json!({ "failed": tests.failed, "unfinished": unfinished }),
        words.join("; "),
    ))
}
