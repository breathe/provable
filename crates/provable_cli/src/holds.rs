//! What a binary cache keeps (docs/design.md, Resources and cleanup: What the binary cache
//! keeps): each gate says, in the cache, what its channel needs kept there, and a collection
//! of the cache deletes what nothing holds once it has been there for [`GRACE`].
//!
//! A gate writes `provable/holds/<repository>/<target>.json` each time it publishes a
//! channel ([`write`]): what the channel names now and named before its last move, and the
//! newest path each deployment that publishes what it verified proved. A collection
//! ([`collect`]) reads every such file, follows what each path references through the
//! cache's own records (`<hash>.narinfo`), and deletes each record nothing holds that is
//! older than the grace, then the archive it names. A holds file not written for [`LAPSE`]
//! holds nothing.
//!
//! Until holds files have been seen for [`LAPSE`], a collection deletes nothing and says
//! what it would have deleted: a gate writes its file when it publishes, so a channel that
//! has not moved since gates began writing them is not yet held, and would otherwise lose
//! what it offers. A channel no gate has published to for that long lapses anyway.
//!
//! What a collection learned of each record is kept beside its records
//! (`<cache>/collections/cache/<cache>/narinfos.json`), since a record never changes once
//! written: one entry for each path the cache holds, dropped when the path is deleted.

use crate::objects::Objects;
use provable_records::files;
use provable_trust::Acquired;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub const SCHEMA: &str = "provable.holds.v1";
pub const COLLECTION_SCHEMA: &str = "provable.cache_collection.v1";
/// How long a path nothing holds is kept after it was pushed: a build pushed for an
/// admission that waits on another system is named by no channel yet.
pub const GRACE: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// How long a holds file holds after it was last written.
pub const LAPSE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A collection is due at least this often, since a path becomes collectable by age alone.
pub const EVERY: Duration = Duration::from_secs(24 * 60 * 60);

/// What one gate's channel holds in a binary cache.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Holds {
    pub schema: String,
    /// Where the channel is published: its remote's URL, or the repository's folder when it
    /// has none.
    pub repository: String,
    pub target: String,
    /// The channel's commit.
    pub at: String,
    /// When the gate wrote it.
    pub written: String,
    /// The store paths it holds, each with what it references.
    pub paths: Vec<String>,
}

/// The object a gate's holds are kept as.
pub fn object(repository: &str, target: &str) -> String {
    format!("provable/holds/{}/{target}.json", provable_records::digest(repository))
}

/// Write what `target`'s channel holds, as the repository holding `flake` has it, to
/// `objects` (written as `with`): the object's name and what it says, or none when the
/// target has no channel.
pub fn write(
    flake: &Path,
    repository: &str,
    target: &str,
    objects: &Objects,
    with: Option<&Acquired>,
) -> Result<Option<(String, Holds)>, String> {
    let Some((at, paths)) = crate::channel::held(flake, target)? else {
        return Ok(None);
    };
    let holds = Holds {
        schema: SCHEMA.into(),
        repository: repository.to_owned(),
        target: target.to_owned(),
        at,
        written: provable_steps::timestamp(SystemTime::now()),
        paths,
    };
    let name = object(repository, target);
    let bytes = serde_json::to_vec_pretty(&holds).expect("plain data");
    objects.replace(&name, &bytes, with)?;
    Ok(Some((name, holds)))
}

/// What came of a gate saying what its channel holds, recorded beside its admission
/// (`<state>/holds/<target>/<commit>/<run>.json`): where it was said and what, or why it
/// was not.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldsSaid {
    pub target: String,
    /// The commit the gate admitted.
    pub commit: String,
    /// Where it was said, as the cache's URL names it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub object: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holds: Option<Holds>,
    /// Why it was not said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

impl provable_records::Schema for HoldsSaid {
    const SCHEMA: &'static str = "provable.holds_said.v1";
}

impl HoldsSaid {
    pub fn of(target: &str, commit: &str, wrote: Result<(String, Holds), String>) -> HoldsSaid {
        let (said, why) = match wrote {
            Ok(said) => (Some(said), None),
            Err(why) => (None, Some(why)),
        };
        let (object, holds) = said.unzip();
        HoldsSaid {
            target: target.to_owned(),
            commit: commit.to_owned(),
            object,
            holds,
            why,
        }
    }

    /// In words.
    pub fn said(&self) -> String {
        match (&self.object, &self.holds) {
            (Some(object), Some(holds)) => format!(
                "the binary cache keeps what the channel names ({}), as {object} said at {}",
                match holds.paths.len() {
                    1 => "1 path".to_owned(),
                    paths => format!("{paths} paths"),
                },
                holds.written
            ),
            _ => format!(
                "what the channel holds was not said in the binary cache ({}); its collection keeps it only while an \
                 earlier holds file says so",
                self.why.as_deref().unwrap_or("it does not say why")
            ),
        }
    }
}

/// The newest record of saying what the channel of `target` holds for `commit`.
pub fn newest(state: &Path, target: &str, commit: &str) -> Option<HoldsSaid> {
    files::record(files::within(&state.join("holds").join(target).join(commit)).last()?)
}

/// What a collection knows of one record (`<hash>.narinfo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Narinfo {
    pub store_path: String,
    /// The archive it names, as an object (`nar/…`).
    pub url: String,
    /// The hash of each path it references.
    pub references: Vec<String>,
    /// The archive's size, in bytes.
    pub file_size: u64,
}

/// What a store path's hash is: the 32 letters its name begins with.
fn hash_of(path: &str) -> Option<String> {
    let name = path.rsplit('/').next()?;
    let hash = name.get(..32)?;
    hash.bytes().all(|b| b.is_ascii_alphanumeric()).then(|| hash.to_owned())
}

/// A record as a binary cache keeps it: `Key: value` lines.
pub fn parse_narinfo(text: &str) -> Result<Narinfo, String> {
    let field = |name: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(": ").map(str::trim))
    };
    let store_path = field("StorePath").ok_or("no StorePath")?.to_owned();
    let url = field("URL").ok_or("no URL")?.to_owned();
    let references = field("References")
        .unwrap_or_default()
        .split_whitespace()
        .filter_map(hash_of)
        .collect();
    let file_size = field("FileSize").and_then(|size| size.parse().ok()).unwrap_or(0);
    Ok(Narinfo {
        store_path,
        url,
        references,
        file_size,
    })
}

/// One collection of a binary cache, as it ended:
/// `<cache>/collections/cache/<cache>/<started>-<pid>-<number>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CacheCollection {
    pub schema: String,
    /// The cache's URL.
    pub cache: String,
    pub started: String,
    pub ended: String,
    pub seconds: f64,
    pub pid: u32,
    pub command: String,
    /// Each holds file read, and whether it had lapsed.
    pub holds: Vec<HoldsRead>,
    /// The paths the cache has, and how many of those something holds.
    pub paths: usize,
    pub held: usize,
    /// Held by nothing and younger than the grace: kept for now.
    pub young: usize,
    /// Held by nothing and older than the grace: deleted, or, while holds files have been
    /// seen for less than the lapse, what would have been (`deleting` false).
    pub collectable: usize,
    pub collectable_bytes: u64,
    pub deleting: bool,
    /// When holds files were first seen in this cache.
    pub holds_since: Option<String>,
    /// What could not be done, each as said; a collection that could not read a holds file
    /// deletes nothing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HoldsRead {
    pub object: String,
    pub repository: String,
    pub target: String,
    pub written: String,
    pub paths: usize,
    pub lapsed: bool,
}

/// What a collection keeps beside its records.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Memo {
    /// When holds files were first seen.
    holds_since: Option<String>,
    /// The holds files at the last collection, by name, with when each was written.
    holds: BTreeMap<String, String>,
    /// When the last collection ended.
    last: Option<String>,
    narinfos: BTreeMap<String, Narinfo>,
}

/// The folder of one cache's collections under `cache` (the machine's cache folder).
pub fn folder(cache: &Path, url: &str) -> PathBuf {
    cache
        .join("collections")
        .join("cache")
        .join(provable_records::digest(url))
}

fn read_memo(folder: &Path) -> Memo {
    files::json(&folder.join("narinfos.json")).unwrap_or_default()
}

fn at(text: &str) -> Option<SystemTime> {
    let millis = u64::try_from(provable_steps::millis(text)?).ok()?;
    Some(SystemTime::UNIX_EPOCH + Duration::from_millis(millis))
}

/// Whether a collection of the cache at `url` is due: when none has run, or it is [`EVERY`]
/// since one did. Nothing is asked of the cache: what a moved channel let go waits out the
/// grace in any case, so a day is soon enough.
pub fn due(cache: &Path, url: &str, now: SystemTime) -> bool {
    read_memo(&folder(cache, url))
        .last
        .as_deref()
        .and_then(at)
        .is_none_or(|last| now.duration_since(last).unwrap_or_default() >= EVERY)
}

/// Collect the binary cache at `url` (`objects`, deleted from as `with`), as of `now`,
/// keeping what it learned and its record under `cache`.
pub fn collect(
    cache: &Path,
    url: &str,
    objects: &Objects,
    with: Option<&Acquired>,
    now: SystemTime,
) -> Result<CacheCollection, String> {
    let began = Instant::now();
    let started = provable_steps::timestamp(SystemTime::now());
    let folder = folder(cache, url);
    fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut reading = Reading {
        objects,
        with,
        memo: read_memo(&folder),
        errors: vec![],
    };
    let (holds, roots) = reading.holds(now)?;
    // What the cache has: each record at its top, with when it was written.
    let listed: BTreeMap<String, SystemTime> = objects
        .listed("", with)?
        .into_iter()
        .filter_map(|object| {
            let hash = object.name.strip_suffix(".narinfo")?;
            (hash.len() == 32).then(|| (hash.to_owned(), object.written))
        })
        .collect();
    reading.memo.narinfos.retain(|hash, _| listed.contains_key(hash));
    let held = reading.referenced(roots, &listed);

    // Holds files have been seen for as long as one lapses, and every one was read: only
    // then is anything deleted.
    let since = reading.memo.holds_since.as_deref().and_then(at);
    let deleting = reading.errors.is_empty() && since.is_some_and(|since| older(now, since, LAPSE));
    let (mut young, mut collectable, mut collectable_bytes) = (0, 0, 0);
    for (hash, written) in listed.iter().filter(|(hash, _)| !held.contains(*hash)) {
        if !older(now, *written, GRACE) {
            young += 1;
            continue;
        }
        let deleted = reading.narinfo(hash).and_then(|info| {
            collectable += 1;
            collectable_bytes += info.file_size;
            if deleting {
                reading.delete(hash, &info, &folder, &started)?;
            }
            Ok(())
        });
        reading.errors.extend(deleted.err());
    }

    let Reading { mut memo, errors, .. } = reading;
    let ended = provable_steps::timestamp(SystemTime::now());
    memo.last = Some(ended.clone());
    let collection = CacheCollection {
        schema: COLLECTION_SCHEMA.into(),
        cache: url.to_owned(),
        started: started.clone(),
        ended,
        seconds: began.elapsed().as_secs_f64(),
        pid: std::process::id(),
        command: std::env::args().collect::<Vec<_>>().join(" "),
        holds,
        paths: listed.len(),
        held: held.len(),
        young,
        collectable,
        collectable_bytes,
        deleting,
        holds_since: memo.holds_since.clone(),
        errors,
    };
    files::replace(
        &folder.join("narinfos.json"),
        serde_json::to_vec(&memo).expect("plain data"),
    )?;
    files::add_json(&folder, &started, &collection)?;
    Ok(collection)
}

/// Whether at `now` it is as long as `by` since `written`.
fn older(now: SystemTime, written: SystemTime, by: Duration) -> bool {
    now.duration_since(written).unwrap_or_default() >= by
}

/// A binary cache as a collection reads it, with what is remembered of it from the last.
struct Reading<'a> {
    objects: &'a Objects,
    with: Option<&'a Acquired>,
    memo: Memo,
    errors: Vec<String>,
}

impl Reading<'_> {
    /// Every holds file, and the paths that those that have not lapsed hold.
    fn holds(&mut self, now: SystemTime) -> Result<(Vec<HoldsRead>, Vec<String>), String> {
        let (mut holds, mut roots, mut seen) = (vec![], BTreeSet::new(), BTreeMap::new());
        for name in self.objects.list("provable/holds", self.with)? {
            let read = self
                .objects
                .get(&name, self.with)
                .and_then(|bytes| bytes.ok_or("it is gone".to_owned()))
                .and_then(|bytes| serde_json::from_slice::<Holds>(&bytes).map_err(|e| e.to_string()));
            let held = match read {
                Ok(held) => held,
                Err(why) => {
                    self.errors.push(format!("{}: {why}", self.objects.named(&name)));
                    continue;
                }
            };
            let lapsed = at(&held.written).is_none_or(|written| older(now, written, LAPSE));
            if !lapsed {
                roots.extend(held.paths.iter().filter_map(|path| hash_of(path)));
            }
            seen.insert(name.clone(), held.written.clone());
            holds.push(HoldsRead {
                object: name,
                repository: held.repository,
                target: held.target,
                written: held.written,
                paths: held.paths.len(),
                lapsed,
            });
        }
        if self.memo.holds_since.is_none() && !seen.is_empty() {
            self.memo.holds_since = Some(provable_steps::timestamp(now));
        }
        self.memo.holds = seen;
        Ok((holds, roots.into_iter().collect()))
    }

    /// The record of the path whose hash is `hash`, read once and remembered.
    fn narinfo(&mut self, hash: &str) -> Result<Narinfo, String> {
        if let Some(known) = self.memo.narinfos.get(hash) {
            return Ok(known.clone());
        }
        let name = format!("{hash}.narinfo");
        let named = self.objects.named(&name);
        let bytes = self.objects.get(&name, self.with)?.ok_or(format!("{named} is gone"))?;
        let parsed = parse_narinfo(&String::from_utf8_lossy(&bytes)).map_err(|e| format!("{named}: {e}"))?;
        self.memo.narinfos.insert(hash.to_owned(), parsed.clone());
        Ok(parsed)
    }

    /// What the paths in `next` reference, through the records, of what the cache has: them
    /// included.
    fn referenced(&mut self, mut next: Vec<String>, listed: &BTreeMap<String, SystemTime>) -> BTreeSet<String> {
        let mut held = BTreeSet::new();
        while let Some(hash) = next.pop() {
            if !listed.contains_key(&hash) || !held.insert(hash.clone()) {
                continue;
            }
            match self.narinfo(&hash) {
                Ok(info) => next.extend(info.references.into_iter().filter(|r| !held.contains(r))),
                Err(why) => self.errors.push(why),
            }
        }
        held
    }

    /// Delete a path, and note it in the collection's log. The record first, so the cache
    /// never lists a path it cannot give.
    fn delete(&mut self, hash: &str, info: &Narinfo, folder: &Path, started: &str) -> Result<(), String> {
        self.objects.delete(&format!("{hash}.narinfo"), self.with)?;
        self.objects.delete(&info.url, self.with)?;
        let line = serde_json::json!({
            "at": started,
            "pid": std::process::id(),
            "path": info.store_path,
            "bytes": info.file_size,
        });
        let _ = crate::roots::note(&folder.join("collected.jsonl"), &line.to_string(), 32 << 20);
        self.memo.narinfos.remove(hash);
        Ok(())
    }
}
