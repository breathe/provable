use crate::files::{beside, listed};
use crate::{Created, Error, Name, Store};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// Records as files under one root directory: `<root>/<name>`.
///
/// A create writes the bytes to a private temporary file beside the record, forces it to the
/// device, then hard-links it to the record's name. The link fails when the name exists, so
/// two writers of one name leave the first one's record and the second is confirmed or
/// refused by comparison. A reader never sees a partial record.
#[derive(Debug, Clone)]
pub struct DirectoryStore {
    root: PathBuf,
}

impl DirectoryStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        DirectoryStore { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

fn io<'a>(op: &'static str, path: &'a Path) -> impl FnOnce(std::io::Error) -> Error + 'a {
    move |source| Error::Io {
        op,
        path: path.to_path_buf(),
        source,
    }
}

impl Store for DirectoryStore {
    fn create(&self, name: &Name, bytes: &[u8]) -> Result<Created, Error> {
        let path = name.under(&self.root);
        let parent = path.parent().expect("a name has at least one segment under the root");
        fs::create_dir_all(parent).map_err(io("create directory", parent))?;

        let temporary = beside(&path);
        let written = (|| {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
                .map_err(io("create", &temporary))?;
            file.write_all(bytes).map_err(io("write", &temporary))?;
            file.sync_all().map_err(io("sync", &temporary))?;
            match fs::hard_link(&temporary, &path) {
                Ok(()) => {
                    File::open(parent)
                        .and_then(|d| d.sync_all())
                        .map_err(io("sync directory", parent))?;
                    Ok(Created::New)
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => match self.read(name)? {
                    Some(existing) if existing == bytes => Ok(Created::Confirmed),
                    _ => Err(Error::Conflict { name: name.clone() }),
                },
                Err(error) => Err(Error::Io {
                    op: "link",
                    path: path.clone(),
                    source: error,
                }),
            }
        })();
        // The temporary file is ours alone; its removal failing leaves a hidden file and no record.
        let _ = fs::remove_file(&temporary);
        written
    }

    fn read(&self, name: &Name) -> Result<Option<Vec<u8>>, Error> {
        let path = name.under(&self.root);
        match fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Error::Io {
                op: "read",
                path,
                source: error,
            }),
        }
    }

    fn list(&self, prefix: &Name) -> Result<Vec<Name>, Error> {
        let directory = prefix.under(&self.root);
        // What is not a file, or has no name of a record's, is no record.
        let is_file = |file: &String| fs::symlink_metadata(directory.join(file)).is_ok_and(|meta| meta.is_file());
        let names = listed(&directory)?.into_iter().filter(is_file);
        Ok(names
            .filter_map(|file| Name::new(format!("{prefix}/{file}")).ok())
            .collect())
    }
}
