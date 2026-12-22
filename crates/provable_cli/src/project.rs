//! Whose a signed record is (docs/design.md, A machine signs as itself).
//!
//! A machine signs what it says of every project with one pair of keys, so a signature
//! alone does not say which project it is of: the record does, by the name the project's
//! flake declares (`provable.project`). What follows a project names it, and refuses what
//! is another's or says nobody's, though a key it pins signed it.
//!
//! A flake that declares no name has its records written in the version before they named
//! one, which an earlier provable reads: a project is named once all that follow it can
//! read the version that says so.

use provable_records::Schema;
use serde::Serialize;

/// A record that names its project, when its flake declares one.
pub trait OfProject: Schema + Serialize {
    /// The version it is written in when it names none.
    const UNNAMED: &'static str;
    fn project(&self) -> Option<&str>;
}

#[derive(Serialize)]
#[serde(transparent)]
struct Unnamed<'a, T>(&'a T);

impl<T: OfProject> Schema for Unnamed<'_, T> {
    const SCHEMA: &'static str = T::UNNAMED;
}

/// The bytes of `record`, in the version that names its project when it has one.
pub fn encode<T: OfProject>(record: &T) -> Result<Vec<u8>, String> {
    match record.project() {
        Some(_) => provable_records::encode(record),
        None => provable_records::encode(&Unnamed(record)),
    }
    .map_err(|e| e.to_string())
}

/// Why `name` is no project's name, or `None` when it may be one: a name is signed on a
/// line of its own, and is typed by those who follow the project.
pub fn misnamed(name: &str) -> Option<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    (name.is_empty() || !name.chars().all(plain)).then(|| {
        format!("provable.project is {name:?}: a project's name is letters, digits, `-`, `_` and `.`, and at least one")
    })
}

/// Why a record that names the project `named` is refused by what follows `followed`, or
/// `None` when it is taken. What names no project it follows takes any.
pub fn refused(followed: Option<&str>, named: Option<&str>) -> Option<String> {
    match (followed?, named) {
        (followed, Some(named)) if named == followed => None,
        (followed, Some(named)) => Some(format!("is of the project {named:?} and not of {followed:?}")),
        (followed, None) => Some(format!(
            "names no project, and {followed:?} is what is followed: its flake declares no provable.project, or it was signed before it did"
        )),
    }
}
