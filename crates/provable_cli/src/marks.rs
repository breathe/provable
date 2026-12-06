//! Marked data: strings planted where nothing a flake declares should consume them, and
//! looked for in what a step leaves behind.
//!
//! Provable cannot watch what a command reads. It can put something where a command should
//! not read, and look for where it turns up. A marker is a random string of one shape, so
//! it is found by its shape wherever it is: `pvmark_` and twenty-six letters and digits.
//! `provable mark new` makes one for a person to plant (in a variable of their shell, a
//! credentials file a tool looks for, a temporary folder), `provable mark plant FILE`
//! plants one in a file, and both write down where it was planted under the marker's hash,
//! never the marker. At the end of a step provable scans the step's log and events, and
//! the step record says what was scanned and which markers were in it. A marker in a
//! step's output is something no key holds having reached what the step did.
//!
//! This sees what flows, not what is read: a marker read and never printed, or printed in
//! another form, is not seen. Nothing here refuses or stops anything: a finding is
//! recorded, and what is done about one is for whoever reads it.

use provable_records::{DirectoryStore, Name, Schema};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What every marker starts with.
pub const START: &str = "pvmark_";
/// How many characters follow it, each one of [`ALPHABET`]: 130 bits.
pub const BODY: usize = 26;
const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";

/// Where a marker was planted, as whoever planted it said (`<marks>/<hash>.json`). The
/// marker itself is not here: a registry that held them would be the one place to read
/// them all from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    /// The SHA-256 of the marker, in hex: how a step record names one it saw.
    pub marker: String,
    /// Where it was planted, in the planter's words.
    pub planted: String,
    /// The file it was planted in, for one `provable mark plant` wrote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    pub at: String,
}

impl Schema for Marker {
    const SCHEMA: &'static str = "provable.marker.v1";
}

/// One marker seen in something scanned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    /// The marker's hash.
    pub marker: String,
    /// What it was in: `log`, `events`, or a file's path.
    #[serde(rename = "in")]
    pub within: String,
    /// The line it was on, from 1, and the byte it started at.
    pub line: usize,
    pub byte: usize,
}

/// What a step record says of the scan (`output.marks`): what was scanned and how much, so
/// that "none seen" is a statement about something, and each marker seen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Scanned {
    pub scanned: Vec<String>,
    pub bytes: u64,
    pub seen: Vec<Seen>,
    /// Why something that should have been scanned was not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<String>,
}

/// Where this machine's markers are written down: `$HOME/.local/state/provable-marks`.
pub fn default_root() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(|home| PathBuf::from(home).join(".local/state/provable-marks"))
}

/// A marker's hash.
pub fn hash(marker: &str) -> String {
    Sha256::digest(marker.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The marker these 17 bytes spell: five bits to a character.
pub fn spelled(random: &[u8; 17]) -> String {
    let mut marker = String::from(START);
    for place in 0..BODY {
        let bit = place * 5;
        let pair = u16::from(random[bit / 8]) << 8 | u16::from(*random.get(bit / 8 + 1).unwrap_or(&0));
        marker.push(ALPHABET[usize::from(pair >> (11 - bit % 8)) & 31] as char);
    }
    marker
}

/// A new marker, from the system's random bytes.
pub fn new() -> Result<String, String> {
    let mut random = [0u8; 17];
    fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut random))
        .map_err(|error| format!("/dev/urandom: {error}"))?;
    Ok(spelled(&random))
}

/// Each marker in `bytes`, by where it starts: the start, then exactly [`BODY`] characters
/// of the alphabet, and no more of them after.
pub fn find(bytes: &[u8]) -> Vec<(usize, &str)> {
    let of_body = |byte: &u8| ALPHABET.contains(byte);
    let mut found = vec![];
    let mut from = 0;
    while let Some(at) = bytes[from..]
        .windows(START.len())
        .position(|window| window == START.as_bytes())
    {
        let start = from + at;
        let body = &bytes[start + START.len()..];
        let length = body.iter().take_while(|byte| of_body(byte)).count();
        if length == BODY {
            let end = start + START.len() + BODY;
            // The alphabet is ASCII, so this is text.
            found.push((start, std::str::from_utf8(&bytes[start..end]).unwrap_or_default()));
        }
        from = start + START.len();
    }
    found
}

/// Each marker in `bytes`, as seen in `within`.
pub fn seen(bytes: &[u8], within: &str) -> Vec<Seen> {
    find(bytes)
        .into_iter()
        .map(|(byte, marker)| Seen {
            marker: hash(marker),
            within: within.to_owned(),
            line: bytes[..byte].iter().filter(|b| **b == b'\n').count() + 1,
            byte,
        })
        .collect()
}

/// Scan each of `files`, named as a step record names it; one that is not there was not
/// written (a step whose command printed nothing) and is scanned as empty.
pub fn scan(files: &[(&str, &Path)]) -> Scanned {
    let mut scanned = Scanned::default();
    for (within, path) in files {
        match fs::read(path) {
            Ok(bytes) => {
                scanned.bytes += bytes.len() as u64;
                scanned.seen.extend(seen(&bytes, within));
                scanned.scanned.push((*within).to_owned());
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => scanned.scanned.push((*within).to_owned()),
            Err(error) => scanned.unread.push(format!("{within}: {error}")),
        }
    }
    scanned
}

/// Write down where `marker` was planted.
pub fn register(root: &Path, marker: &str, planted: &str, file: Option<&Path>) -> Result<Marker, String> {
    fs::create_dir_all(root).map_err(|error| format!("{}: {error}", root.display()))?;
    let record = Marker {
        marker: hash(marker),
        planted: planted.to_owned(),
        file: file.map(|file| file.display().to_string()),
        at: provable_steps::timestamp(SystemTime::now()),
    };
    let name = Name::new(format!("{}.json", record.marker)).map_err(|error| error.to_string())?;
    provable_records::create(&DirectoryStore::new(root), &name, &record).map_err(|error| format!("{name}: {error}"))?;
    Ok(record)
}

/// Plant a new marker in `file`, which must not exist, and write down that it is there.
pub fn plant(root: &Path, file: &Path, planted: Option<&str>) -> Result<Marker, String> {
    use std::io::Write as _;
    let marker = new()?;
    let mut made = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(file)
        .map_err(|error| format!("{}: {error}", file.display()))?;
    writeln!(made, "{marker}").map_err(|error| format!("{}: {error}", file.display()))?;
    let file = file.canonicalize().unwrap_or_else(|_| file.to_path_buf());
    let said = planted.map_or_else(|| format!("the file {}", file.display()), str::to_owned);
    register(root, &marker, &said, Some(&file))
}

/// Every marker written down in `root`, the oldest first.
pub fn registered(root: &Path) -> Vec<Marker> {
    let mut markers: Vec<Marker> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .filter_map(|entry| provable_records::decode(&fs::read(entry.ok()?.path()).ok()?).ok())
        .collect();
    markers.sort_by(|a: &Marker, b: &Marker| (&a.at, &a.marker).cmp(&(&b.at, &b.marker)));
    markers
}

/// Where the marker with this hash was planted, as this machine wrote it down; none for a
/// marker planted elsewhere, or by something that wrote nothing down.
pub fn planted(root: &Path, marker: &str) -> Option<String> {
    let name = Name::new(format!("{marker}.json")).ok()?;
    let record: Marker = provable_records::decode(&fs::read(root.join(name.to_string())).ok()?).ok()?;
    Some(record.planted)
}

/// Whether a planted file still holds its marker: `Some(true)` when it does, `Some(false)`
/// when the file is gone or holds something else, none for a marker planted in no file.
pub fn in_place(marker: &Marker) -> Option<bool> {
    let file = marker.file.as_deref()?;
    Some(fs::read(file).is_ok_and(|bytes| find(&bytes).iter().any(|(_, found)| hash(found) == marker.marker)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// A marker is found wherever it is put, whatever is around it, once, where it starts;
    /// and what was scanned holds its hash and never the marker.
    #[test]
    fn a_marker_is_found_wherever_it_is_put() {
        crate::properties::holds(
            &(
                any::<[u8; 17]>(),
                prop::collection::vec(any::<u8>(), 0..200),
                prop::collection::vec(any::<u8>(), 0..200),
            ),
            |(random, before, after)| {
                let marker = spelled(&random);
                prop_assert_eq!(marker.len(), START.len() + BODY);
                // What follows it is not more of its own alphabet, or it would be another
                // string: a marker is a whole word of its shape.
                let after: Vec<u8> = after.into_iter().skip_while(|byte| ALPHABET.contains(byte)).collect();
                // And what is around it holds no marker of its own.
                prop_assume!(find(&before).is_empty() && find(&after).is_empty());
                let mut text = before.clone();
                text.extend(marker.as_bytes());
                text.extend(&after);
                let found = find(&text);
                prop_assert!(found.contains(&(before.len(), marker.as_str())), "{:?}", found);
                let seen = seen(&text, "log");
                prop_assert!(
                    seen.iter()
                        .any(|seen| seen.marker == hash(&marker) && seen.byte == before.len())
                );
                prop_assert!(!serde_json::to_string(&seen).unwrap().contains(&marker));
                Ok(())
            },
        );
    }

    /// Nothing but the whole shape is a marker: one cut short, one that runs on, and text
    /// with none in it.
    #[test]
    fn nothing_but_the_whole_shape_is_a_marker() {
        crate::properties::holds(
            &(any::<[u8; 17]>(), 0usize..BODY, "[a-z2-7]{1,5}"),
            |(random, kept, more)| {
                let marker = spelled(&random);
                let short = [&marker[..START.len() + kept], " then"].concat();
                let long = [marker.as_str(), more.as_str()].concat();
                prop_assert!(find(short.as_bytes()).is_empty());
                prop_assert!(find(long.as_bytes()).is_empty());
                Ok(())
            },
        );
        assert!(find(b"pvmark_ is what a marker starts with").is_empty());
    }

    #[test]
    fn a_planted_file_is_written_down_by_hash_and_checked_in_place() {
        let folder = tempfile::tempdir().unwrap();
        let (root, file) = (folder.path().join("marks"), folder.path().join("credentials"));
        let marker = plant(&root, &file, Some("where a tool looks for credentials")).unwrap();
        let held = fs::read_to_string(&file).unwrap();
        assert_eq!(hash(held.trim()), marker.marker);
        // The registry names it by hash and says where; the marker is in the file alone.
        let written = fs::read_to_string(root.join(format!("{}.json", marker.marker))).unwrap();
        assert!(!written.contains(held.trim()) && written.contains("where a tool looks"));
        assert_eq!(registered(&root), std::slice::from_ref(&marker));
        assert_eq!(
            planted(&root, &marker.marker).as_deref(),
            Some("where a tool looks for credentials")
        );
        assert_eq!(in_place(&marker), Some(true));
        // A file that exists is not written over, and a planted file that is gone is said.
        assert!(plant(&root, &file, None).is_err());
        fs::remove_file(&file).unwrap();
        assert_eq!(in_place(&marker), Some(false));
        // One planted by hand has no file to look in.
        let by_hand = register(&root, &new().unwrap(), "a variable of the shell", None).unwrap();
        assert_eq!(in_place(&by_hand), None);
    }

    #[test]
    fn a_scan_says_what_it_read_and_where_each_marker_was() {
        let folder = tempfile::tempdir().unwrap();
        let marker = new().unwrap();
        let log = folder.path().join("unit.log");
        fs::write(&log, format!("one\ntwo KEY={marker}\n")).unwrap();
        let scanned = scan(&[("log", &log), ("events", &folder.path().join("absent"))]);
        assert_eq!(scanned.scanned, ["log", "events"]);
        assert_eq!(scanned.bytes, fs::metadata(&log).unwrap().len());
        assert_eq!(
            scanned.seen,
            [Seen {
                marker: hash(&marker),
                within: "log".into(),
                line: 2,
                byte: "one\ntwo KEY=".len(),
            }]
        );
    }
}
