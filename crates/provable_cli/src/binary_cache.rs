//! The binary cache a run reads and writes: what a flake declares of it with what was given
//! for the run put over it, the authorities it is reached with, and how its URL says that
//! what is pushed there is written.

use provable_judgement::declared::DeclaredCache;
use provable_trust::{Acquired, Routes};
use std::path::PathBuf;

/// The binary cache in force for a run.
/// The binary cache in force for a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinaryCache {
    /// A Nix store URL, for example `file:///srv/cache`.
    pub url: String,
    /// The public keys a path pushed there must be signed by, one of them at least.
    pub public_keys: Vec<String>,
    /// The authority that reads the cache, had on this machine, when the flake names one.
    pub reads: Option<Acquired>,
    /// The authority that writes to it, or why this machine has not got it: asked for only
    /// when something is pushed, so a machine that only reads needs no route for it.
    pub writes: Result<Option<Acquired>, String>,
    /// The authority whose key signs what is pushed, or why this machine has not got it:
    /// had by `build` alone, when no signing key was given for the run.
    pub signs: Result<Option<Acquired>, String>,
    /// The build entries, by name, whose outputs are pushed as they are and not compressed
    /// (`provable.binaryCache.uncompressed`).
    pub uncompressed: Vec<String>,
}

/// `url`, a binary cache's, as one that what is pushed to is written to uncompressed: Nix's
/// own setting for such a store. A URL that says how it compresses says so for everything
/// else pushed there: what the flake says does not compress is still pushed as it is.
pub fn uncompressed(url: &str) -> String {
    let (address, settings) = url.split_once('?').unwrap_or((url, ""));
    let mut kept: Vec<&str> = settings
        .split('&')
        .filter(|setting| !setting.is_empty() && !setting.starts_with("compression="))
        .collect();
    kept.push("compression=none");
    format!("{address}?{}", kept.join("&"))
}

/// The size of one part of a file pushed in parts: 64 MiB. An object store takes a file in
/// at most ten thousand parts, so Nix's own 5 MiB ends at 48 GiB and makes two thousand
/// requests of a file of ten.
const PART_BYTES: u64 = 64 * 1024 * 1024;

/// `url`, a binary cache's, as one a large file is pushed to in parts. An object store
/// refuses a file over 5 GiB sent as one request, and Nix sends each file as one unless
/// its store is told otherwise (`multipart-upload`, which it applies to files over
/// 100 MiB). Only an `s3://` address has the setting; one that already says is left as it
/// is.
pub fn in_parts(url: &str) -> String {
    if !url.starts_with("s3://") || url.contains("multipart-upload=") {
        return url.to_owned();
    }
    let separator = if url.contains('?') { '&' } else { '?' };
    let size = match url.contains("multipart-chunk-size=") {
        true => String::new(),
        false => format!("&multipart-chunk-size={PART_BYTES}"),
    };
    format!("{url}{separator}multipart-upload=true{size}")
}

/// A binary cache given for one run, over the one the flake declares: a cache's folder and
/// keys belong to a machine, not to the project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CacheOverride {
    pub url: Option<String>,
    /// When any are given, these and not the flake's.
    pub public_keys: Vec<String>,
    /// How this machine has the authorities the cache needs.
    pub routes: Routes,
}

/// The cache in force for a run, and the key to sign what it pushes, when the URL names one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub cache: BinaryCache,
    /// The authority the flake names for signing, for `build` to have when no key was given.
    pub sign_authority: Option<String>,
}

/// `url` without its `secret-key` parameter, and that key's path. Nix store URLs carry the key
/// a store signs with this way; provable records the URL without it.
pub fn split_cache_url(url: &str) -> (String, Option<PathBuf>) {
    let Some((base, query)) = url.split_once('?') else {
        return (url.to_owned(), None);
    };
    let mut key = None;
    let kept: Vec<&str> = query
        .split('&')
        .filter(|parameter| match parameter.strip_prefix("secret-key=") {
            Some(path) => {
                key = Some(PathBuf::from(path));
                false
            }
            None => !parameter.is_empty(),
        })
        .collect();
    let url = if kept.is_empty() {
        base.to_owned()
    } else {
        format!("{base}?{}", kept.join("&"))
    };
    (url, key)
}

/// A refusal as provable says it: with how a route is given to this command.
fn said(refusal: provable_trust::Refusal) -> String {
    match &refusal {
        provable_trust::Refusal::NoRoute { authority, .. } => {
            format!("{refusal}, or its key file with --authority {authority}=FILE")
        }
        _ => refusal.to_string(),
    }
}

impl CacheOverride {
    /// The authority `named`, as this machine has it, for a caller that needs it only now.
    pub fn acquire(&self, named: &str) -> Result<Acquired, String> {
        self.routes.acquire(named).map_err(said)
    }

    /// The cache in force: the flake's `declared`, with what was given put over it. A URL
    /// that names a `secret-key` is refused: a key that signs is had by name.
    pub fn apply(&self, declared: Option<DeclaredCache>) -> Result<Applied, String> {
        let raw = self
            .url
            .clone()
            .or_else(|| declared.as_ref().and_then(|c| c.url.clone()))
            .ok_or("no binary cache: the flake declares no provable.binaryCache.url, and neither --binary-cache nor PROVABLE_BINARY_CACHE gives one")?;
        let (url, secret) = split_cache_url(&raw);
        if let Some(secret) = secret {
            return Err(format!(
                "the binary cache's URL names a secret key ({}): a key that signs is had by name, not given in a URL. Name it in the flake (provable.binaryCache.signAuthority) and say how this machine has it (a route: --authority NAME=FILE for a key in a file, or the machine's routes file for a sealed one)",
                secret.display()
            ));
        }
        // The cache's credentials are authorities had by name, never whatever the caller's
        // environment holds.
        let named = declared.clone().unwrap_or_default();
        let sign_authority = named.sign_authority.clone();
        let uncompressed = named.uncompressed.clone();
        // A folder asks for no credentials: a cache given for the run as one (`file://`) is
        // reached without the authorities the flake names for its shared cache, so a machine
        // that has none of them still builds into a folder of its own.
        let folder = url.starts_with("file://");
        let read = named
            .read_authority
            .clone()
            .or(named.write_authority.clone())
            .filter(|_| !folder);
        let write = named.write_authority.or(named.read_authority).filter(|_| !folder);
        let reads = match read {
            Some(authority) => Some(self.routes.acquire(&authority).map_err(said)?),
            None => None,
        };
        let writes = match write {
            Some(authority) => self.routes.acquire(&authority).map(Some).map_err(said),
            None => Ok(None),
        };
        let public_keys = if self.public_keys.is_empty() {
            declared.map(|c| c.public_keys).unwrap_or_default()
        } else {
            self.public_keys.clone()
        };
        if public_keys.is_empty() {
            return Err(format!(
                "no public key to read {url} back with: give --public-key, or declare provable.binaryCache.publicKeys"
            ));
        }
        Ok(Applied {
            cache: BinaryCache {
                url,
                public_keys,
                reads,
                writes,
                signs: Ok(None),
                uncompressed,
            },
            sign_authority,
        })
    }
}
