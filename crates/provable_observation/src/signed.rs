//! Whether what provable says on a ref is signed as it must be.
//!
//! A commit is signed by an SSH key, as Git signs one, and where a co-signing key is pinned
//! its record is signed by that key too ([`Cosignature`]).

use provable_records::Schema;
use provable_supervise::git::git;
use provable_trust::algorithms::{COSIGN, bare, verifies};
use provable_trust::base64::{base64, unbase64};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// The keys pinned for a ref, each without its comment: a commit on it is signed by one of
/// `commit`, when there are any, and co-signed by one of `cosign`, when there are any.
#[derive(Debug, Clone, Default)]
pub struct Pinned {
    pub commit: Vec<String>,
    pub cosign: Vec<String>,
}

impl Pinned {
    pub fn of(keys: &[String]) -> Pinned {
        let (cosign, commit) = keys
            .iter()
            .map(|key| bare(key))
            .partition(|key: &String| key.split(' ').next() == Some(COSIGN));
        Pinned { commit, cosign }
    }

    /// Which of the keys signed the commit `at`; none when none did.
    pub fn signer(&self, repository: &Path, at: &str) -> Result<Option<String>, String> {
        let Some(key) = signer_of(repository, at).filter(|key| self.commit.contains(key)) else {
            return Ok(None);
        };
        Ok(signed_by(repository, at, std::slice::from_ref(&key))?.then_some(key))
    }

    /// Which of the co-signing keys made `held`, over `message`; none when none did.
    pub fn cosigner(&self, held: &Cosignature, message: &[u8]) -> Result<Option<String>, String> {
        let key = held.key();
        if !self.cosign.contains(&key) {
            return Ok(None);
        }
        Ok(verifies(&held.public, message, &held.signature)?.then_some(key))
    }
}

/// A channel's second signature, by a post-quantum key: `channel.sig` beside the record. It
/// is over [`crate::channel::cosigned`], so over the record, the generated flake, and how many times the
/// channel has moved. A commit's own signature is by an SSH key, which today is of an
/// algorithm a quantum computer breaks wherever hardware holds it; this one is by a key of
/// an algorithm it does not break, which hardware also holds. What follows a channel that
/// pins both requires both, and takes no record whose count of moves is not past the last
/// it followed: whoever broke the first key cannot make the second signature, and cannot
/// offer again an earlier record that has one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cosignature {
    /// The key's algorithm: `mldsa65`.
    pub algorithm: String,
    /// The public key, in base64, as the key's line has it.
    pub public: String,
    /// How many times the channel has moved, this move counted.
    pub moves: u64,
    /// The signature, in base64.
    pub signature: String,
}

impl Schema for Cosignature {
    const SCHEMA: &'static str = "provable.cosignature.v1";
}

impl Cosignature {
    /// The key's line.
    pub fn key(&self) -> String {
        format!("{} {}", self.algorithm, self.public)
    }
}

/// Git's settings to sign and verify with `ssh-keygen`. A person's own settings may name
/// another program, which signs their commits with their key and must not sign a channel.
pub const BY_SSH_KEYGEN: [&str; 4] = ["-c", "gpg.format=ssh", "-c", "gpg.ssh.program=ssh-keygen"];

/// Whether `commit` in `repository` is signed by one of the SSH public keys `keys`: Git's
/// own check (`git verify-commit`), with those keys as the only allowed signers.
pub fn signed_by(repository: &Path, commit: &str, keys: &[String]) -> Result<bool, String> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let signers = std::env::temp_dir().join(format!("provable-signers-{}-{next}", std::process::id()));
    let lines: String = keys.iter().map(|key| format!("provable {}\n", bare(key))).collect();
    fs::write(&signers, lines).map_err(|e| format!("{}: {e}", signers.display()))?;
    let allowed = format!("gpg.ssh.allowedSignersFile={}", signers.display());
    let verified = git(
        repository,
        &[&BY_SSH_KEYGEN[..], &["-c", &allowed, "verify-commit", commit]].concat(),
    );
    let _ = fs::remove_file(&signers);
    Ok(verified.is_ok())
}

/// The SSH public key that signed `commit`, as a key line (`ssh-ed25519 AAAA…`), read from
/// the signature the commit carries: a signature names its key. None when the commit is not
/// signed so. That the signature is good is another question ([`signed_by`]).
pub fn signer_of(repository: &Path, commit: &str) -> Option<String> {
    let object = git(repository, &["cat-file", "commit", commit]).ok()?;
    // The header's first line follows `gpgsig `, and each line after it a space.
    let mut armored = String::new();
    let mut within = false;
    for line in object.lines() {
        if let Some(first) = line.strip_prefix("gpgsig ") {
            within = true;
            armored.push_str(first.trim());
        } else if within && line.starts_with(' ') {
            armored.push_str(line.trim());
        } else if within || line.is_empty() {
            break;
        }
    }
    let body = armored
        .strip_prefix("-----BEGIN SSH SIGNATURE-----")?
        .strip_suffix("-----END SSH SIGNATURE-----")?;
    let bytes = unbase64(body).ok()?;
    // An SSH signature: `SSHSIG`, a version, then the public key as SSH writes a string.
    let rest = bytes.strip_prefix(b"SSHSIG")?.get(4..)?;
    let string = |from: &[u8]| -> Option<Vec<u8>> {
        let length = u32::from_be_bytes(from.get(..4)?.try_into().ok()?) as usize;
        from.get(4..4 + length).map(<[u8]>::to_vec)
    };
    let key = string(rest)?;
    let kind = String::from_utf8(string(&key)?).ok()?;
    Some(format!("{kind} {}", base64(&key)))
}
