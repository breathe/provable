use crate::Error;
use std::fmt;
use std::path::{Path, PathBuf};

/// A record's name in a store: `/`-separated segments of ASCII letters, digits, `.`, `_`
/// and `-`, none empty, none `.` or `..`, none starting with `.`. The same name means the
/// same record in every store, local or remote.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(String);

impl Name {
    pub fn new(name: impl Into<String>) -> Result<Self, Error> {
        let name = name.into();
        let refuse = |reason| {
            Err(Error::InvalidName {
                name: name.clone(),
                reason,
            })
        };
        if name.is_empty() {
            return refuse("empty");
        }
        if name.len() > 1024 {
            return refuse("longer than 1024 bytes");
        }
        for segment in name.split('/') {
            if segment.is_empty() {
                return refuse("empty segment (leading, trailing or doubled /)");
            }
            if segment.starts_with('.') {
                return refuse("a segment starts with '.'");
            }
            if !segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
            {
                return refuse("a character other than ASCII letters, digits, '.', '_', '-' and '/'");
            }
        }
        Ok(Name(name))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path of this name under `root`.
    pub(crate) fn under(&self, root: &Path) -> PathBuf {
        self.0
            .split('/')
            .fold(root.to_path_buf(), |path, segment| path.join(segment))
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}
