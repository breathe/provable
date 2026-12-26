//! What a repository is told of the takes of its commits: how each ended, by the repository
//! that took, on the machine where both are.

use provable_observation::admissions;
use provable_records::{DirectoryStore, Name, Schema, files};
use provable_steps::admission;
use provable_steps::take::{Came, TakeRecord, recorded_as};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A take of an admitted commit, as the repository whose gate admitted it is told of it
/// (`<state>/taken_by/<target>/<commit>/<at>-<consumer>.json`): that a consumer took it and
/// was refused for it, a contradiction of what the input's gate admitted, or took it and
/// admitted it. The input learns a change it admitted broke a consumer without asking it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TakenBy {
    /// The consumer's checkout, the input's name there, and its take's record.
    pub consumer: String,
    pub input: String,
    pub take: String,
    pub target: String,
    pub commit: String,
    pub at: String,
    /// How the take ended (`Came::name`), and whether that contradicts the admission.
    pub ended: String,
    pub contradicts: bool,
    /// The consumer's checks that did not pass, when that is why.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed: Vec<String>,
    pub said: String,
}

impl Schema for TakenBy {
    const SCHEMA: &'static str = "provable.taken_by.v1";
}

/// Tell each repository here whose gate admitted the commit `record` took for `target` (a
/// repository a run has happened in, `status::registered`) how the take ended, when it
/// says something of the commit: admitted, or refused for what the commit did with the
/// consumer's (its checks, its builds, its gate). An ending that says nothing of it (the
/// lock could not move, the consumer's own command failed, publishing, an interruption)
/// is not told. Returns the records written.
pub fn tell_input(cache: &Path, consumer: &Path, target: &str, record: &TakeRecord) -> Vec<PathBuf> {
    use admission::Came::{Admitted, BuildsFailed, ChecksFailed, NotPublished, Refused};
    let (began, found) = (&record.began, &record.ended.found);
    let contradicts = match found.came {
        Came::Attempt(ChecksFailed | BuildsFailed | Refused) => true,
        // One that could not be published was admitted all the same.
        Came::Attempt(Admitted | NotPublished) => false,
        _ => return vec![],
    };
    let (input, commit) = (&began.of, &began.work.commit);
    let consumer = consumer.canonicalize().unwrap_or_else(|_| consumer.to_path_buf());
    let told = TakenBy {
        consumer: consumer.display().to_string(),
        input: input.clone(),
        take: recorded_as(Path::new(""), input, &began.name).display().to_string(),
        target: target.to_owned(),
        commit: commit.clone(),
        at: began.began.clone(),
        ended: found.came.name(),
        contradicts,
        failed: found.failed.clone(),
        said: record.ended.said.clone(),
    };
    let from = provable_records::digest(&told.consumer);
    let mut written = vec![];
    for folder in crate::status::registered(cache) {
        let state = folder.join(".provable");
        if folder == consumer || !admissions::any(&state, target, commit) {
            continue;
        }
        let Ok(name) = Name::new(format!("taken_by/{target}/{commit}/{}-{from}.json", began.name)) else {
            continue;
        };
        // What the input is told is evidence of the consumer's; not told, the take stands.
        match provable_records::create(&DirectoryStore::new(&state), &name, &told) {
            Ok(_) => written.push(state.join(name.as_str())),
            Err(error) => eprintln!("provable take: {} was not told: {error}", folder.display()),
        }
    }
    written
}

/// The newest of each consumer's takes of `commit` for `target`, as the repository whose
/// state folder is `state` was told of them.
pub fn taken_by(state: &Path, target: &str, commit: &str) -> Vec<TakenBy> {
    let folder = state.join("taken_by").join(target).join(commit);
    let mut newest: std::collections::BTreeMap<String, TakenBy> = Default::default();
    for told in files::within(&folder)
        .iter()
        .filter_map(|file| files::record::<TakenBy>(file))
    {
        newest.insert(told.consumer.clone(), told);
    }
    newest.into_values().collect()
}
