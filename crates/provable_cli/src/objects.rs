//! Small objects kept where a binary cache is: a folder, or an object store.
//!
//! A binary cache is reached through Nix, which reads and writes store paths there and
//! nothing else. What provable keeps beside them (passes shared between machines) is read
//! and written here: in a folder (`file://`) as files, and in an object store (`s3://`) by
//! the two requests that takes, a GET and a PUT, sent with `curl`, which signs them with the
//! credentials of the authority the cache is read or written as. No cloud command or
//! library. An object is written once: one that is there is left as it is.

use provable_trust::Acquired;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Where objects are kept: what a binary cache's URL names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Objects {
    Folder(PathBuf),
    /// `base` is where an object's name is appended (`https://host/bucket`).
    Store {
        base: String,
        region: String,
        profile: String,
    },
}

/// The key and secret an object store's requests are signed with.
struct Credentials {
    key: String,
    secret: String,
    token: Option<String>,
}

/// What a request sends: an object's bytes (a PUT), or that it is to be deleted.
#[derive(Clone, Copy)]
enum Sends<'a> {
    Bytes(&'a [u8]),
    Delete,
}

/// An object's name, and when it was last written, as a listing says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub written: std::time::SystemTime,
}

/// A folder of this process's own, which only this user can enter, removed with the value.
struct Private(PathBuf);

impl Private {
    fn new() -> Result<Private, String> {
        use std::os::unix::fs::DirBuilderExt as _;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        let folder = crate::scratch::temporary().join(format!("provable-objects-{}-{nanos}", std::process::id()));
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&folder)
            .map_err(|e| format!("{}: {e}", folder.display()))?;
        Ok(Private(folder))
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A value inside a `curl` configuration's double quotes.
fn quoted(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

impl Objects {
    /// What `url`, a binary cache's, names. Another kind of store than a folder or an
    /// object store keeps no objects of provable's.
    pub fn of(url: &str) -> Result<Objects, String> {
        let (base, query) = url.split_once('?').unwrap_or((url, ""));
        let parameter = |name: &str| {
            query
                .split('&')
                .find_map(|p| p.strip_prefix(name).and_then(|rest| rest.strip_prefix('=')))
                .map(str::to_owned)
        };
        if let Some(folder) = base.strip_prefix("file://") {
            return Ok(Objects::Folder(PathBuf::from(folder)));
        }
        if let Some(bucket) = base.strip_prefix("s3://") {
            let region = parameter("region").unwrap_or_else(|| "us-east-1".into());
            let base = match parameter("endpoint") {
                Some(endpoint) if endpoint.contains("://") => format!("{}/{bucket}", endpoint.trim_end_matches('/')),
                Some(endpoint) => format!(
                    "{}://{}/{bucket}",
                    parameter("scheme").unwrap_or_else(|| "https".into()),
                    endpoint.trim_end_matches('/')
                ),
                None => format!("https://{bucket}.s3.{region}.amazonaws.com"),
            };
            return Ok(Objects::Store {
                base,
                region,
                profile: parameter("profile").unwrap_or_else(|| "default".into()),
            });
        }
        Err(format!(
            "{url} is neither a folder (file://) nor an object store (s3://), so nothing but store paths is kept there"
        ))
    }

    /// Where the object `name` is, as a person would find it.
    pub fn named(&self, name: &str) -> String {
        match self {
            Objects::Folder(folder) => folder.join(name).display().to_string(),
            Objects::Store { base, .. } => format!("{base}/{name}"),
        }
    }

    /// The credentials `with` gives for this store's profile: an authority of an object
    /// store is a credentials file, as Nix reads one.
    fn credentials(&self, with: Option<&Acquired>) -> Result<Option<Credentials>, String> {
        let (Objects::Store { profile, .. }, Some(with)) = (self, with) else {
            return Ok(None);
        };
        let text = fs::read_to_string(&with.file).map_err(|e| format!("the authority {}: {e}", with.authority))?;
        let mut inside = false;
        let mut found = std::collections::BTreeMap::new();
        for line in text.lines().map(str::trim) {
            if let Some(section) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                inside = section.trim() == profile;
            } else if let (true, Some((name, value))) = (inside, line.split_once('=')) {
                found.insert(name.trim().to_owned(), value.trim().to_owned());
            }
        }
        match (found.remove("aws_access_key_id"), found.remove("aws_secret_access_key")) {
            (Some(key), Some(secret)) => Ok(Some(Credentials {
                key,
                secret,
                token: found.remove("aws_session_token"),
            })),
            _ => Err(format!(
                "the authority {} holds no key and secret for the profile {profile:?}, which the store's URL names",
                with.authority
            )),
        }
    }

    /// One request to an object store: the status it answered with, and the body, which is
    /// read from `folder`. The credentials are told to `curl` on its standard input, never
    /// as an argument.
    fn request(&self, name: &str, with: Option<&Acquired>, sends: Option<Sends>) -> Result<(String, Vec<u8>), String> {
        let Objects::Store { region, .. } = self else {
            unreachable!("a folder is read as files");
        };
        let what = self.named(name);
        let private = Private::new()?;
        let answer = private.0.join("answer");
        let mut config = format!(
            "url = \"{}\"\noutput = \"{}\"\n",
            quoted(&what),
            quoted(&answer.display().to_string())
        );
        if let Some(credentials) = self.credentials(with)? {
            config.push_str(&format!(
                "user = \"{}:{}\"\naws-sigv4 = \"aws:amz:{}:s3\"\n",
                quoted(&credentials.key),
                quoted(&credentials.secret),
                quoted(region)
            ));
            if let Some(token) = credentials.token {
                config.push_str(&format!("header = \"x-amz-security-token: {}\"\n", quoted(&token)));
            }
        }
        match sends {
            Some(Sends::Bytes(bytes)) => {
                use sha2::Digest as _;
                let body = private.0.join("body");
                fs::write(&body, bytes).map_err(|e| format!("{}: {e}", body.display()))?;
                let digest: String = sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect();
                config.push_str(&format!(
                    "request = \"PUT\"\ndata-binary = \"@{}\"\nheader = \"Content-Type: application/json\"\nheader = \"x-amz-content-sha256: {digest}\"\n",
                    quoted(&body.display().to_string())
                ));
            }
            Some(Sends::Delete) => config.push_str("request = \"DELETE\"\n"),
            None => {}
        }
        let mut child = Command::new("curl")
            .args(["--silent", "--show-error", "--max-time", "30", "--config", "-"])
            .args(["--write-out", "%{http_code}"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            // Nothing of the caller's reaches it: no proxy's credentials, no netrc.
            .env_remove("CURL_HOME")
            .spawn()
            .map_err(|e| format!("{what}: curl: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(config.as_bytes())
                .map_err(|e| format!("{what}: curl: {e}"))?;
        }
        let output = child.wait_with_output().map_err(|e| format!("{what}: curl: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "{what}: the request could not be made: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let status = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        Ok((status, fs::read(&answer).unwrap_or_default()))
    }

    /// What a store said when it refused, cut short: it names the reason and holds no secret.
    fn refused(&self, name: &str, with: Option<&Acquired>, status: &str, body: &[u8]) -> String {
        let said: String = String::from_utf8_lossy(body).chars().take(400).collect();
        format!(
            "{} answered {status}{}: {}",
            self.named(name),
            match with {
                Some(with) => format!(" to the authority {}", with.authority),
                None => " to a request with no credentials".into(),
            },
            said.trim()
        )
    }

    /// The object `name`, or none when there is no such object.
    pub fn get(&self, name: &str, with: Option<&Acquired>) -> Result<Option<Vec<u8>>, String> {
        match self {
            Objects::Folder(folder) => match fs::read(folder.join(name)) {
                Ok(bytes) => Ok(Some(bytes)),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(format!("{}: {error}", self.named(name))),
            },
            Objects::Store { .. } => {
                let (status, body) = self.request(name, with, None)?;
                match status.as_str() {
                    "200" => Ok(Some(body)),
                    "404" => Ok(None),
                    _ => Err(self.refused(name, with, &status, &body)),
                }
            }
        }
    }

    /// The names of the objects under the folder `prefix` (which ends with no `/`), in
    /// order; none when there is no such folder. A store is asked for them a page at a
    /// time (`ListObjectsV2`).
    pub fn list(&self, prefix: &str, with: Option<&Acquired>) -> Result<Vec<String>, String> {
        let mut names = vec![];
        match self {
            Objects::Folder(folder) => {
                let mut folders = vec![folder.join(prefix)];
                while let Some(within) = folders.pop() {
                    let entries = match fs::read_dir(&within) {
                        Ok(entries) => entries,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                        Err(error) => return Err(format!("{}: {error}", within.display())),
                    };
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.is_dir() {
                            folders.push(path);
                        } else if let Some(name) = path.strip_prefix(folder).ok().and_then(Path::to_str) {
                            names.push(name.to_owned());
                        }
                    }
                }
            }
            Objects::Store { .. } => {
                let mut next: Option<String> = None;
                loop {
                    let mut asked = format!("?list-type=2&prefix={}", coded(&format!("{prefix}/")));
                    if let Some(token) = &next {
                        asked = format!("?continuation-token={}&{}", coded(token), &asked[1..]);
                    }
                    let (status, body) = self.request(&asked, with, None)?;
                    if status != "200" {
                        return Err(self.refused(&asked, with, &status, &body));
                    }
                    let page = String::from_utf8_lossy(&body);
                    names.extend(within(&page, "Key"));
                    next = within(&page, "NextContinuationToken").into_iter().next();
                    if next.is_none() || within(&page, "IsTruncated").first().map(String::as_str) != Some("true") {
                        break;
                    }
                }
            }
        }
        names.sort();
        Ok(names)
    }

    /// Keep `bytes` as the object `name`, unless there is one: whether it was written.
    pub fn put(&self, name: &str, bytes: &[u8], with: Option<&Acquired>) -> Result<bool, String> {
        if self.get(name, with)?.is_some() {
            return Ok(false);
        }
        match self {
            Objects::Folder(folder) => {
                let to = folder.join(name);
                let write = |to: &Path| -> std::io::Result<()> {
                    fs::create_dir_all(to.parent().expect("an object's name has a folder"))?;
                    // Whole or not there: written beside its name, then given it.
                    let beside = to.with_extension(format!("{}.part", std::process::id()));
                    fs::write(&beside, bytes)?;
                    fs::rename(&beside, to)
                };
                write(&to).map_err(|e| format!("{}: {e}", to.display()))?;
            }
            Objects::Store { .. } => {
                let (status, body) = self.request(name, with, Some(Sends::Bytes(bytes)))?;
                if status != "200" {
                    return Err(self.refused(name, with, &status, &body));
                }
            }
        }
        Ok(true)
    }

    /// Keep `bytes` as the object `name`, over whatever is there: for an object that says
    /// what something holds now, which is replaced as that changes.
    pub fn replace(&self, name: &str, bytes: &[u8], with: Option<&Acquired>) -> Result<(), String> {
        match self {
            Objects::Folder(folder) => {
                let to = folder.join(name);
                let write = |to: &Path| -> std::io::Result<()> {
                    fs::create_dir_all(to.parent().expect("an object's name has a folder"))?;
                    let beside = to.with_extension(format!("{}.part", std::process::id()));
                    fs::write(&beside, bytes)?;
                    fs::rename(&beside, to)
                };
                write(&to).map_err(|e| format!("{}: {e}", to.display()))
            }
            Objects::Store { .. } => {
                let (status, body) = self.request(name, with, Some(Sends::Bytes(bytes)))?;
                match status.as_str() {
                    "200" => Ok(()),
                    _ => Err(self.refused(name, with, &status, &body)),
                }
            }
        }
    }

    /// Delete the object `name`; one that is not there is deleted already.
    pub fn delete(&self, name: &str, with: Option<&Acquired>) -> Result<(), String> {
        match self {
            Objects::Folder(folder) => match fs::remove_file(folder.join(name)) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(format!("{}: {error}", self.named(name))),
            },
            Objects::Store { .. } => {
                let (status, body) = self.request(name, with, Some(Sends::Delete))?;
                match status.as_str() {
                    "200" | "204" | "404" => Ok(()),
                    _ => Err(self.refused(name, with, &status, &body)),
                }
            }
        }
    }

    /// The objects directly in the folder `prefix` (`""`: the top), each with when it was
    /// last written, in order of name: not those in folders below it. A store is asked a
    /// page at a time (`ListObjectsV2`, with `/` as the delimiter).
    pub fn listed(&self, prefix: &str, with: Option<&Acquired>) -> Result<Vec<Listed>, String> {
        let mut found = vec![];
        match self {
            Objects::Folder(folder) => {
                let within = folder.join(prefix);
                let entries = match fs::read_dir(&within) {
                    Ok(entries) => entries,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
                    Err(error) => return Err(format!("{}: {error}", within.display())),
                };
                for entry in entries.flatten() {
                    let path = entry.path();
                    let Ok(meta) = entry.metadata() else { continue };
                    if !meta.is_file() {
                        continue;
                    }
                    if let (Some(name), Ok(written)) =
                        (path.strip_prefix(folder).ok().and_then(Path::to_str), meta.modified())
                    {
                        found.push(Listed {
                            name: name.to_owned(),
                            written,
                        });
                    }
                }
            }
            Objects::Store { .. } => {
                let folder = if prefix.is_empty() {
                    String::new()
                } else {
                    format!("{prefix}/")
                };
                let mut next: Option<String> = None;
                loop {
                    let mut asked = format!("?list-type=2&delimiter=%2F&prefix={}", coded(&folder));
                    if let Some(token) = &next {
                        asked = format!("?continuation-token={}&{}", coded(token), &asked[1..]);
                    }
                    let (status, body) = self.request(&asked, with, None)?;
                    if status != "200" {
                        return Err(self.refused(&asked, with, &status, &body));
                    }
                    let page = String::from_utf8_lossy(&body);
                    for contents in within(&page, "Contents") {
                        let (Some(name), Some(written)) = (
                            within(&contents, "Key").into_iter().next(),
                            within(&contents, "LastModified").into_iter().next(),
                        ) else {
                            continue;
                        };
                        let written = crate::sample::millis(&written)
                            .and_then(|ms| u64::try_from(ms).ok())
                            .map(|ms| std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms))
                            .ok_or(format!(
                                "{}: {name} was last written at {written:?}, which is not a time",
                                self.named(prefix)
                            ))?;
                        found.push(Listed { name, written });
                    }
                    next = within(&page, "NextContinuationToken").into_iter().next();
                    if next.is_none() || within(&page, "IsTruncated").first().map(String::as_str) != Some("true") {
                        break;
                    }
                }
            }
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(found)
    }
}

/// Every byte of `text` that is not a letter, a digit or one of `-._~` as its code.
fn coded(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (byte as char).to_string(),
            other => format!("%{other:02X}"),
        })
        .collect()
}

/// Each value of the element `tag` in the XML `text`, its entities read back.
fn within(text: &str, tag: &str) -> Vec<String> {
    text.split(&format!("<{tag}>"))
        .skip(1)
        .filter_map(|rest| rest.split_once(&format!("</{tag}>")).map(|(value, _)| value))
        .map(|value| {
            value
                .replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&amp;", "&")
        })
        .collect()
}
