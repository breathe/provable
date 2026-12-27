//! Who signs what provable says on a ref, and whether it is signed so.
//!
//! A commit is signed by an SSH key, as Git signs one, and where a co-signing key is pinned
//! its record is signed by that key too ([`Cosignature`]). A key is a file, a sealed one, or
//! one the machine's hardware holds, had by name through a route.

use crate::refs::Publication;
use provable_records::Schema;
use provable_supervise::git::{git, given, told};
use provable_trust::algorithms::{COSIGN, bare};
use provable_trust::base64::{base64, unbase64};
use provable_trust::hardware::Key;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
        Ok(crate::shared::verifies(&held.public, message, &held.signature)?.then_some(key))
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

/// What signs a channel's commit.
pub enum Signer<'a> {
    /// An SSH secret key in a file.
    Key(PathBuf),
    /// A key the machine's hardware holds.
    Hardware(&'a Key),
}

impl Signer<'_> {
    fn named(&self) -> String {
        match self {
            Signer::Key(key) => key.display().to_string(),
            Signer::Hardware(key) => format!("the hardware key {}", key.handle.display()),
        }
    }
}

/// The commit `unsigned` of `repository`, signed by the hardware key `key`: the same commit
/// with the SSH signature Git expects over it, as a new object. Git signs by handing a key
/// file to `ssh-keygen`; a key that cannot be read is asked for the signature here and the
/// signed commit written as Git writes one.
pub fn sign_commit(repository: &Path, unsigned: &str, key: &Key) -> Result<String, String> {
    // What the signature is over: the commit exactly as it is without one.
    let payload = provable_supervise::git::bytes(repository, &[], &["cat-file", "commit", unsigned])?;
    let signature = key.helper.ssh_signature(&key.handle, "git", &payload)?;
    let Some(headers) = payload.windows(2).position(|pair| pair == b"\n\n") else {
        return Err(format!(
            "the commit {unsigned} has no message to put a signature before"
        ));
    };
    // A header's later lines each start with a space.
    let mut signed = payload[..headers].to_vec();
    signed.extend(b"\ngpgsig ");
    signed.extend(signature.trim_end().replace('\n', "\n ").into_bytes());
    signed.extend(&payload[headers..]);
    told(repository, &["hash-object", "-t", "commit", "-w", "--stdin"], &signed)
}

/// Do what Git asks of its SSH signing program (`gpg.ssh.program`) as the authority `name`.
///
/// Git runs `PROGRAM -Y sign -n git -f KEY [-U] FILE` and reads the signature from
/// `FILE.sig`. The hardware key signs, so no secret key exists as a file. KEY is the public
/// key that Git's `user.signingKey` names: if it is another key, signing is refused instead
/// of using a key the caller did not choose. Only Git's own namespace is signed.
///
/// Every other operation only verifies, so it goes to `ssh-keygen` unchanged, and its exit
/// status is returned.
pub fn sign_for_git(routes: &provable_trust::Routes, name: &str, asked: &[String]) -> Result<i32, String> {
    let words: Vec<&str> = asked.iter().map(String::as_str).collect();
    let ["-Y", operation, rest @ ..] = &words[..] else {
        return Err("this is what Git runs to sign: it begins with -Y OPERATION".into());
    };
    if *operation != "sign" {
        let status = Command::new("ssh-keygen")
            .args(asked)
            .status()
            .map_err(|e| format!("ssh-keygen: {e}"))?;
        return Ok(status.code().unwrap_or(1));
    }
    let (chosen, file) = match *rest {
        ["-n", "git", "-f", chosen, file] | ["-n", "git", "-f", chosen, "-U", file] => (chosen, file),
        _ => {
            return Err(format!(
                "only a signature Git asks for is made (-Y sign -n git -f KEY FILE), not {}",
                words.join(" ")
            ));
        }
    };
    let read = |file: &str| fs::read(file).map_err(|e| format!("{file}: {e}"));
    let key = routes.key(name).map_err(|refusal| refusal.to_string())?;
    let public = bare(&key.public()?);
    let wanted = bare(&String::from_utf8_lossy(&read(chosen)?));
    if wanted != public {
        return Err(format!(
            "Git's user.signingKey is not {name}'s key: set it to \"key::{public}\""
        ));
    }
    let signature = key.helper.ssh_signature(&key.handle, "git", &read(file)?)?;
    let signed = format!("{file}.sig");
    fs::write(&signed, signature).map_err(|e| format!("{signed}: {e}"))?;
    Ok(0)
}

/// The public key of the SSH secret key in `key`, as `<type> <base64>`.
pub fn public_of(key: &Path) -> Result<String, String> {
    let output = Command::new("ssh-keygen")
        .arg("-y")
        .arg("-f")
        .arg(key)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("ssh-keygen: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{} is not an SSH secret key ssh-keygen can read without a passphrase: {}",
            key.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(bare(&String::from_utf8_lossy(&output.stdout)))
}

/// Git's settings to sign and verify with `ssh-keygen`. A person's own settings may name
/// another program, which signs their commits with their key and must not sign a channel.
const BY_SSH_KEYGEN: [&str; 4] = ["-c", "gpg.format=ssh", "-c", "gpg.ssh.program=ssh-keygen"];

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

/// An authority that signs, as a machine has it: a key in a file (one that is kept so, or a
/// sealed one, unsealed for as long as this value is), or a key its hardware holds.
pub struct Held {
    pub key: Option<PathBuf>,
    /// The key, when the hardware holds it.
    pub hardware: Option<Key>,
    _opened: Option<provable_trust::Acquired>,
}

impl Held {
    /// How `routes` have `authority`, which signs `what` (for what a refusal says).
    pub fn of(routes: &provable_trust::Routes, authority: &str, what: &str) -> Result<Held, String> {
        use provable_trust::Form;
        let refused = |refusal| format!("{what}: {refusal}");
        let had = routes.check(authority).map_err(refused)?;
        let (mut key, mut hardware, mut opened) = (None, None, None);
        match had.form {
            Form::File => key = Some(had.source),
            // A sealed key is unsealed for this one use, into a private file that is gone when
            // it is: a key no hardware can hold (an algorithm it has not) is kept this way, and
            // signs as a key file does.
            Form::Sealed | Form::Vault => {
                let acquired = routes.acquire(authority).map_err(refused)?;
                key = Some(acquired.file.clone());
                opened = Some(acquired);
            }
            Form::Hardware => hardware = Some(routes.key(authority).map_err(refused)?),
        }
        Ok(Held {
            key,
            hardware,
            _opened: opened,
        })
    }
}

/// What signs `reference` with what `to` gives, and its public key; none when no key was
/// given and the target pins none. A key the target does not pin does not sign.
pub fn signer_for<'a>(to: &Publication<'a>, reference: &str) -> Result<Option<(Signer<'a>, String)>, String> {
    // The keys the commit itself may be signed by: every pinned key but the co-signing ones.
    let ssh_keys = Pinned::of(to.keys).commit;
    let signer = match (to.key, to.hardware) {
        (None, None) if ssh_keys.is_empty() => None,
        (None, None) => {
            return Err(format!(
                "{reference} is signed (the target's channelKeys) and the target names no channelAuthority that this machine has: a key signs a channel by name, through a route"
            ));
        }
        (Some(key), _) => {
            let key = key.canonicalize().map_err(|e| format!("{}: {e}", key.display()))?;
            let public = public_of(&key)?;
            Some((Signer::Key(key), public))
        }
        (None, Some(key)) => {
            let public = bare(&key.public()?);
            Some((Signer::Hardware(key), public))
        }
    };
    if let Some((signer, public)) = &signer
        && !ssh_keys.is_empty()
        && !ssh_keys.contains(public)
    {
        return Err(format!(
            "{} ({public}) is not one of the target's channelKeys, so it does not sign {reference}",
            signer.named()
        ));
    }
    Ok(signer)
}

/// The commits provable makes on its refs are provable's, whoever runs the gate.
fn by_provable() -> [(&'static str, &'static OsStr); 4] {
    [
        ("GIT_AUTHOR_NAME", "provable"),
        ("GIT_AUTHOR_EMAIL", "provable@localhost"),
        ("GIT_COMMITTER_NAME", "provable"),
        ("GIT_COMMITTER_EMAIL", "provable@localhost"),
    ]
    .map(|(name, value)| (name, OsStr::new(value)))
}

/// A commit of `tree` after `parents`, signed by `signing` when there is one: a key file
/// signs as Git signs with one; a hardware key signs the commit Git made.
pub fn commit_signed(
    flake: &Path,
    tree: &str,
    message: &str,
    parents: &[&str],
    signing: &Option<(Signer, String)>,
) -> Result<String, String> {
    let signer = match signing {
        Some((Signer::Key(key), _)) => Some(format!("user.signingkey={}", key.display())),
        _ => None,
    };
    let mut commit = vec![];
    if let Some(signer) = &signer {
        commit.extend(BY_SSH_KEYGEN);
        commit.extend(["-c", signer.as_str()]);
    }
    commit.extend(["commit-tree", tree, "-m", message]);
    if signer.is_some() {
        commit.push("-S");
    }
    for parent in parents {
        commit.extend(["-p", parent]);
    }
    let mut at = given(flake, &by_provable(), &commit)?.trim().to_owned();
    if let Some((Signer::Hardware(key), _)) = signing {
        at = sign_commit(flake, &at, key)?;
    }
    Ok(at)
}

/// A key that co-signs, and its public key in base64.
pub struct Cosigner<'a> {
    key: &'a Key,
    pub public: String,
}

impl Cosigner<'_> {
    /// Its signature of `message`, said with how many `moves` a channel has made, as the
    /// bytes of a [`Cosignature`].
    pub fn sign(&self, message: &[u8], moves: u64) -> Result<Vec<u8>, String> {
        provable_records::encode(&Cosignature {
            algorithm: COSIGN.into(),
            public: self.public.clone(),
            moves,
            signature: base64(&self.key.sign(message)?),
        })
        .map_err(|e| e.to_string())
    }
}

/// The co-signer of what is written to `reference`: none when the target pins no co-signing
/// key, and a refusal when it pins one and none was given, or one it does not pin.
pub fn cosigner_for<'a>(to: &Publication<'a>, reference: &str) -> Result<Option<Cosigner<'a>>, String> {
    match to.cosign {
        Some(key) => {
            let public = key.public_of(COSIGN)?;
            let line = format!("{COSIGN} {public}");
            if !to.keys.iter().any(|listed| bare(listed) == line) {
                return Err(format!(
                    "the co-signer's key ({line}) is not one of the target's channelKeys, so it does not co-sign {reference}"
                ));
            }
            Ok(Some(Cosigner { key, public }))
        }
        None if !Pinned::of(to.keys).cosign.is_empty() => Err(format!(
            "{reference} is co-signed (a {COSIGN} key in the target's channelKeys) and the target names no channelCosigner that this machine has"
        )),
        None => Ok(None),
    }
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

/// The keys a gate signs with, as this machine has them: the authority the target names (a key file, a key its hardware holds, or a sealed key,
/// unsealed until this value goes), and the co-signer the target names.
pub(crate) struct Signers {
    /// The channel's authority; a sealed key stays unsealed for as long as this is.
    held: Option<Held>,
    cosign: Option<Key>,
}

impl Signers {
    pub(crate) fn publication<'a>(&'a self, target: &'a provable_judgement::declared::Target) -> Publication<'a> {
        Publication {
            project: target.project.as_deref(),
            remote: target.channel_remote.as_deref(),
            key: self.held.as_ref().and_then(|held| held.key.as_deref()),
            hardware: self.held.as_ref().and_then(|held| held.hardware.as_ref()),
            keys: &target.channel_keys,
            cosign: self.cosign.as_ref(),
            onto: None,
            turn: None,
        }
    }
}

pub(crate) fn signers(
    routes: &provable_trust::Routes,
    target: &provable_judgement::declared::Target,
) -> Result<Signers, String> {
    let held = match &target.channel_authority {
        Some(authority) => Some(Held::of(routes, authority, "the channel's authority")?),
        None => None,
    };
    // The co-signer the target names, as this machine has it: a key its hardware holds.
    let cosigner = target.channel_cosigner.as_ref().map(|name| routes.key(name));
    let cosign = cosigner
        .transpose()
        .map_err(|refusal| format!("the channel's co-signer: {refusal}"))?;
    Ok(Signers { held, cosign })
}

/// The key this machine signs shared passes with: the authority the target names, as a key
/// its hardware holds.
pub(crate) fn pass_signer(routes: &provable_trust::Routes, authority: &str) -> Result<Key, String> {
    routes.key(authority).map_err(|refusal| match refusal {
        // Another machine may be the one meant to share: this one is then as it should be.
        provable_trust::Refusal::NoRoute { .. } => {
            format!("the authority that signs shared passes: {refusal}, unless only another machine is to share them")
        }
        _ => format!("the authority that signs shared passes: {refusal}"),
    })
}
