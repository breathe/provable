//! The Nix store, read: what its database says is registered, what a phase added to it, and
//! what a garbage collection said it deleted.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// What a garbage collection of the store did, as Nix said it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Garbage {
    /// The store paths it deleted, in the order it named them.
    pub deleted: Vec<String>,
    /// Its last line: how many paths it deleted and what that freed (`3 store paths
    /// deleted, 1.2 MiB freed`).
    pub said: String,
}

/// What `nix store gc` said, read: each `deleting '<path>'` line names a path it deleted
/// (not one under `<store>/trash`, nor the links folder's entries), and its last line says
/// the total.
pub fn garbage(store: &str, said: &str) -> Garbage {
    let prefix = format!("{store}/");
    let deleted = said
        .lines()
        .filter_map(|line| line.trim().strip_prefix("deleting '")?.strip_suffix('\''))
        .filter(|path| {
            path.strip_prefix(&prefix)
                .is_some_and(|name| !name.is_empty() && !name.contains('/') && !name.starts_with('.'))
        })
        .map(str::to_owned)
        .collect();
    let said = said
        .lines()
        .rev()
        .find(|line| line.contains("store paths deleted"))
        .unwrap_or_default()
        .trim()
        .to_owned();
    Garbage { deleted, said }
}

/// A path Nix's store registered, as the store's database has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Registered {
    /// Its row: the store numbers registrations in the order they are made.
    pub id: u64,
    pub path: String,
    pub nar_size: u64,
    /// Built on this machine (Nix's `ultimate`), not fetched or copied in.
    pub built_here: bool,
    /// The names of the keys whose signatures it carries (`cache.example-1` of
    /// `cache.example-1:<signature>`).
    pub signers: Vec<String>,
}

/// The store's newest registration, and the paths registered after the one asked about.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Registrations {
    pub newest: u64,
    pub after: Vec<Registered>,
    /// How many paths the store holds, and their bytes, as of the same read: what a phase
    /// removed is what the store held before, and gained, and does not hold after.
    pub held: Held,
}

/// How many paths a store holds and their bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Held {
    pub paths: u64,
    pub bytes: u64,
}

/// The version of Nix's store database whose layout [`registered_in`] reads: the number
/// in `<state>/db/schema`. Another is not read, and the step says so.
pub const STORE_SCHEMA: &str = "10";

/// What [`Registrations`] the store database under Nix's state folder `state` (usually
/// `/nix/var/nix`) holds. The database is Nix's, readable by any user and read here
/// without writing: one read, of a table its rows are added to in order. A store whose
/// daemon is writing is waited for, up to two seconds.
pub fn registered_in(state: &Path, after: Option<u64>) -> Result<Registrations, String> {
    let schema = state.join("db/schema");
    let version = std::fs::read_to_string(&schema).map_err(|e| format!("{}: {e}", schema.display()))?;
    if version.trim() != STORE_SCHEMA {
        return Err(format!(
            "{} says version {}, and only version {STORE_SCHEMA} is read",
            schema.display(),
            version.trim()
        ));
    }
    let file = state.join("db/db.sqlite");
    let failed = |e: rusqlite::Error| format!("{}: {e}", file.display());
    let mut db = rusqlite::Connection::open_with_flags(
        &file,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(failed)?;
    db.busy_timeout(std::time::Duration::from_secs(2)).map_err(failed)?;
    // One read, so the newest and the rows after agree.
    let read = db.transaction().map_err(failed)?;
    let newest: Option<i64> = read
        .query_row("SELECT max(id) FROM ValidPaths", [], |row| row.get(0))
        .map_err(failed)?;
    let newest = newest.unwrap_or(0) as u64;
    let held = read
        .query_row(
            "SELECT count(*), coalesce(sum(narSize), 0) FROM ValidPaths",
            [],
            |row| {
                Ok(Held {
                    paths: row.get::<_, i64>(0)? as u64,
                    bytes: row.get::<_, i64>(1)? as u64,
                })
            },
        )
        .map_err(failed)?;
    let mut found = vec![];
    if let Some(after) = after {
        let mut rows = read
            .prepare("SELECT id, path, narSize, ultimate, sigs FROM ValidPaths WHERE id > ?1 AND id <= ?2 ORDER BY id")
            .map_err(failed)?;
        let mapped = rows
            .query_map([after as i64, newest as i64], |row| {
                let sigs: Option<String> = row.get(4)?;
                Ok(Registered {
                    id: row.get::<_, i64>(0)? as u64,
                    path: row.get(1)?,
                    nar_size: row.get::<_, Option<i64>>(2)?.unwrap_or(0) as u64,
                    built_here: row.get::<_, Option<i64>>(3)?.unwrap_or(0) != 0,
                    signers: sigs
                        .unwrap_or_default()
                        .split_whitespace()
                        .filter_map(|sig| sig.split_once(':').map(|(name, _)| name.to_owned()))
                        .collect(),
                })
            })
            .map_err(failed)?;
        for registered in mapped {
            found.push(registered.map_err(failed)?);
        }
    }
    Ok(Registrations {
        newest,
        after: found,
        held,
    })
}

/// What a phase added to the store, as a step record says it (`output.store`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Added {
    pub paths: usize,
    pub bytes: u64,
    /// By where each came from: `built_here`, the name of the first key that signed it, or
    /// `unsigned`.
    pub from: BTreeMap<String, Count>,
    /// The largest, at most [`ADDED_LARGEST`], largest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub largest: Vec<AddedPath>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Count {
    pub paths: usize,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddedPath {
    pub path: String,
    pub bytes: u64,
    pub from: String,
}

/// How many of the largest paths a phase added are named.
pub const ADDED_LARGEST: usize = 20;

impl Added {
    pub fn of(registered: &[Registered]) -> Added {
        let mut added = Added::default();
        let mut named = vec![];
        for path in registered {
            let from = match (path.built_here, path.signers.first()) {
                (true, _) => "built_here".to_owned(),
                (false, Some(signer)) => signer.clone(),
                (false, None) => "unsigned".to_owned(),
            };
            added.paths += 1;
            added.bytes += path.nar_size;
            let count = added.from.entry(from.clone()).or_default();
            count.paths += 1;
            count.bytes += path.nar_size;
            named.push(AddedPath {
                path: path.path.clone(),
                bytes: path.nar_size,
                from,
            });
        }
        named.sort_by(|a, b| b.bytes.cmp(&a.bytes).then(a.path.cmp(&b.path)));
        named.truncate(ADDED_LARGEST);
        added.largest = named;
        added
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn registered(id: u64, bytes: u64, built_here: bool, signers: &[&str]) -> Registered {
        Registered {
            id,
            path: format!("/nix/store/{id:032}-p{id}"),
            nar_size: bytes,
            built_here,
            signers: signers.iter().map(|s| s.to_string()).collect(),
        }
    }

    /// The store's database is read as Nix lays it out: rows numbered in the order they are
    /// registered, whether each was built here, and the keys that signed it. Another layout is
    /// not read.
    #[test]
    fn the_stores_database_says_what_was_registered_after_a_point() {
        let state = tempfile::tempdir().unwrap();
        fs::create_dir(state.path().join("db")).unwrap();
        fs::write(state.path().join("db/schema"), "10").unwrap();
        let db = rusqlite::Connection::open(state.path().join("db/db.sqlite")).unwrap();
        // The table as Nix 2 makes it (`src/libstore/schema.sql`).
        db.execute_batch(
            "CREATE TABLE ValidPaths (
                id integer primary key autoincrement not null,
                path text unique not null,
                hash text not null,
                registrationTime integer not null,
                deriver text,
                narSize integer,
                ultimate integer,
                sigs text,
                ca text
            );
            INSERT INTO ValidPaths (path, hash, registrationTime, narSize, ultimate, sigs) VALUES
                ('/nix/store/a', 'h', 1, 10, NULL, NULL),
                ('/nix/store/b', 'h', 2, 20, 1, ''),
                ('/nix/store/c', 'h', 3, NULL, 0, 'cache.example-1:AAAA other-1:BBBB');",
        )
        .unwrap();
        drop(db);
        let read = registered_in(state.path(), None).unwrap();
        assert_eq!((read.newest, read.after.len()), (3, 0));
        let read = registered_in(state.path(), Some(1)).unwrap();
        assert_eq!(
            read.after,
            [
                Registered {
                    path: "/nix/store/b".into(),
                    ..registered(2, 20, true, &[])
                },
                Registered {
                    path: "/nix/store/c".into(),
                    ..registered(3, 0, false, &["cache.example-1", "other-1"])
                }
            ]
        );
        assert!(registered_in(state.path(), Some(3)).unwrap().after.is_empty());

        fs::write(state.path().join("db/schema"), "11").unwrap();
        let refused = registered_in(state.path(), Some(0)).unwrap_err();
        assert!(
            refused.contains("says version 11, and only version 10 is read"),
            "{refused}"
        );

        // A phase that added more than are named names the largest.
        let many: Vec<Registered> = (1..=25).map(|id| registered(id, id * 10, true, &[])).collect();
        let added = Added::of(&many);
        assert_eq!((added.paths, added.largest.len()), (25, ADDED_LARGEST));
        assert_eq!((added.largest[0].bytes, added.largest[19].bytes), (250, 60));
    }

    /// What `nix store gc` says is read for the paths it deleted and its total; the links
    /// folder's entries, and anything not a store path, are not paths.
    #[test]
    fn what_nix_says_of_a_collection_is_read_for_the_paths_it_deleted() {
        let said = "finding garbage collector roots...\ndeleting garbage...\n\
            deleting '/nix/store/aaa-one'\ndeleting '/nix/store/bbb-two.drv'\n\
            deleting '/nix/store/.links/xyz'\ndeleting '/nix/store/trash/ccc'\ndeleting unused links...\n\
            note: hard linking is currently saving 0.0 KiB\n2 store paths deleted, 1.5 MiB freed\n";
        let garbage = garbage("/nix/store", said);
        assert_eq!(garbage.deleted, ["/nix/store/aaa-one", "/nix/store/bbb-two.drv"]);
        assert_eq!(garbage.said, "2 store paths deleted, 1.5 MiB freed");
    }
}
