//! Named credentials, never ambient ones.
//!
//! Code asks for an authority by name. A machine says how each name is had there: its
//! routes. The credential then reaches the one child process that needs it and no other,
//! and every child is started without the credentials its parent happened to have: no
//! inherited cloud variables, no `~/.aws`.
//!
//! This is the first slice of the design's Trust: one kind of route, a bootstrap key in a
//! file only its owner can read, and one kind of consumer, a child that speaks to an
//! S3-compatible object store and reads a shared credentials file. Minted, short-lived
//! credentials, the broker and the audit are not built.

use std::collections::BTreeMap;
use std::fmt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(test)]
mod tests;

/// How this machine has each authority it has: its name, and the file that holds its key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Routes {
    files: BTreeMap<String, PathBuf>,
}

/// An authority, had: its name and the file its key is in. The key itself is never read
/// here; the child that uses it reads the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Acquired {
    pub authority: String,
    pub file: PathBuf,
}

impl Acquired {
    /// What a record says of a use: the authority and its kind of route, never the file's
    /// content.
    pub fn used(&self) -> String {
        format!("{} (key file {})", self.authority, self.file.display())
    }
}

/// Why an authority was not had, with what was asked and what was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The machine names no route for it.
    NoRoute { authority: String, known: Vec<String> },
    /// The route's file is not there, or is no file.
    Unreadable {
        authority: String,
        file: PathBuf,
        error: String,
    },
    /// The route's file can be read by others than its owner.
    Exposed {
        authority: String,
        file: PathBuf,
        mode: u32,
    },
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::NoRoute { authority, known } => write!(
                f,
                "this machine has no route for the authority {authority:?} (it has {known:?}); name its key file: --authority {authority}=FILE or PROVABLE_AUTHORITIES"
            ),
            Refusal::Unreadable { authority, file, error } => write!(
                f,
                "the key file of the authority {authority:?}, {}, cannot be used: {error}",
                file.display()
            ),
            Refusal::Exposed { authority, file, mode } => write!(
                f,
                "the key file of the authority {authority:?}, {}, has mode {mode:o}: others than its owner can read it (chmod 600)",
                file.display()
            ),
        }
    }
}

impl Routes {
    /// Routes written `NAME=FILE`, several separated by commas. A file is an absolute path.
    pub fn parse(text: &str) -> Result<Routes, String> {
        let mut routes = Routes::default();
        for route in text.split(',').filter(|route| !route.trim().is_empty()) {
            routes.add(route.trim())?;
        }
        Ok(routes)
    }

    /// One more route, `NAME=FILE`; a name given again replaces the one before.
    pub fn add(&mut self, route: &str) -> Result<(), String> {
        let wrong = || format!("{route:?} is not a route: write NAME=FILE, FILE an absolute path");
        let (name, file) = route.split_once('=').ok_or_else(wrong)?;
        let named = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.');
        if !named || !Path::new(file).is_absolute() {
            return Err(wrong());
        }
        self.files.insert(name.to_owned(), PathBuf::from(file));
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The authority, when this machine has a route for it and the route's file is a file
    /// only its owner can read. One look, no retry.
    pub fn acquire(&self, authority: &str) -> Result<Acquired, Refusal> {
        let Some(file) = self.files.get(authority) else {
            return Err(Refusal::NoRoute {
                authority: authority.to_owned(),
                known: self.files.keys().cloned().collect(),
            });
        };
        let unreadable = |error: String| Refusal::Unreadable {
            authority: authority.to_owned(),
            file: file.clone(),
            error,
        };
        let metadata = std::fs::metadata(file).map_err(|e| unreadable(e.to_string()))?;
        if !metadata.is_file() {
            return Err(unreadable("it is not a file".into()));
        }
        let mode = metadata.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(Refusal::Exposed {
                authority: authority.to_owned(),
                file: file.clone(),
                mode,
            });
        }
        Ok(Acquired {
            authority: authority.to_owned(),
            file: file.clone(),
        })
    }
}

/// The variables through which a child would find credentials its parent never meant it to
/// have: static keys, a session, a profile, a role to assume.
pub const AMBIENT: [&str; 9] = [
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "AWS_PROFILE",
    "AWS_DEFAULT_PROFILE",
    "AWS_ROLE_ARN",
    "AWS_WEB_IDENTITY_TOKEN_FILE",
    "AWS_CONTAINER_CREDENTIALS_RELATIVE_URI",
    "AWS_CONTAINER_CREDENTIALS_FULL_URI",
];

/// Start `command` with `acquired` and nothing else: the ambient variables removed, the
/// shared credentials and configuration files pointed away from the user's own, the
/// instance's metadata service not asked; and, with an authority, its key file as the one
/// credentials file. Without one the child has no credentials at all.
pub fn deliver(command: &mut Command, acquired: Option<&Acquired>) {
    for variable in AMBIENT {
        command.env_remove(variable);
    }
    command.env("AWS_CONFIG_FILE", "/dev/null");
    command.env("AWS_EC2_METADATA_DISABLED", "true");
    match acquired {
        Some(acquired) => command.env("AWS_SHARED_CREDENTIALS_FILE", &acquired.file),
        None => command.env("AWS_SHARED_CREDENTIALS_FILE", "/dev/null"),
    };
}
