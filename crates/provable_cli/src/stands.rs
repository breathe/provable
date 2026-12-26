//! Where repositories stand with the newest commit of an input, as their takes' records say
//! (`provable show taken`).

use provable_steps::short;
use provable_steps::take::{Came, TakeRecord, takes};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Where one repository is with the newest commit of an input that any of those asked
/// about has a take of, as its own records say.
///
/// Written for a program as `{"stands": "at" | "held" | "unsettled" | "behind", "take":
/// the record, or null}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "stands", content = "take", rename_all = "snake_case")]
pub enum Stands {
    /// It took that commit: admitted through its own gate and pushed.
    At(TakeRecord),
    /// It tried that commit and found something about the two together; it does not try
    /// again until its branch or the input's channel moves.
    Held(TakeRecord),
    /// It tried that commit and the take did not finish or could not be carried out; it
    /// tries again.
    Unsettled(TakeRecord),
    /// It has no take of that commit; its newest take, when it has any, is of another.
    Behind(Option<TakeRecord>),
}

/// The newest commit of `input` that a take in any of `folders` is of, and where each
/// folder's repository is with it. Read from the folders' records alone: no remote is
/// asked, so this is what was found out when each take ran. A repository whose lock was
/// moved to the commit by hand has no take of it, and is said to be behind.
pub fn taken(input: &str, folders: &[PathBuf]) -> (Option<String>, Vec<(PathBuf, Stands)>) {
    let all: Vec<(PathBuf, Vec<TakeRecord>)> = folders
        .iter()
        .map(|folder| (folder.clone(), takes(&folder.join(".provable"), input)))
        .collect();
    let newest = all
        .iter()
        .flat_map(|(_, records)| records)
        .max_by(|a, b| a.began.began.cmp(&b.began.began))
        .map(|record| record.began.work.commit.clone());
    let stands = all
        .into_iter()
        .map(|(folder, mut records)| {
            let of_newest = records
                .iter()
                .rposition(|record| Some(&record.began.work.commit) == newest.as_ref());
            let stands = match of_newest.map(|at| records.swap_remove(at)) {
                None => Stands::Behind(records.pop()),
                Some(record) if record.ended.found.came == Came::ADMITTED => Stands::At(record),
                Some(record) if record.ended.found.came.holds() => Stands::Held(record),
                Some(record) => Stands::Unsettled(record),
            };
            (folder, stands)
        })
        .collect();
    (newest, stands)
}

/// What `provable show taken --json` writes: for a program to read, as the lines are for a
/// person.
pub fn taken_json(input: &str, newest: Option<&str>, stands: &[(PathBuf, Stands)]) -> serde_json::Value {
    serde_json::json!({
        "schema": "provable.taken.v2",
        "input": input,
        "newest": newest,
        "repositories": stands
            .iter()
            .map(|(folder, stands)| {
                let mut said = serde_json::to_value(stands).expect("JSON");
                said["folder"] = folder.display().to_string().into();
                said
            })
            .collect::<Vec<_>>(),
    })
}

/// One line for where a repository is, for a person.
pub fn stands_said(folder: &Path, stands: &Stands) -> String {
    let folder = folder.display();
    let (Stands::At(take) | Stands::Held(take) | Stands::Unsettled(take) | Stands::Behind(Some(take))) = stands else {
        return format!("{folder}: no take recorded");
    };
    let (at, from, commit) = (
        &take.began.began,
        short(&take.began.work.from),
        short(&take.began.work.commit),
    );
    let (came, said) = (take.ended.found.came.name(), &take.ended.said);
    match stands {
        Stands::At(_) => format!("{folder}: at {commit}, admitted {at}"),
        Stands::Held(_) => format!("{folder}: held at {from}: {commit} was tried {at} and ended {came}: {said}"),
        Stands::Unsettled(_) => {
            format!("{folder}: not yet at {commit}: tried {at} and ended {came}, which is tried again: {said}")
        }
        Stands::Behind(_) => format!("{folder}: no take of it; its newest is of {commit}, {at} and ended {came}"),
    }
}
