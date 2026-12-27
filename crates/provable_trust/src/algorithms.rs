//! Where each signature algorithm stands, and what replaces it.
//!
//! Every key provable trusts is of some algorithm, and algorithms do not last: the ones in
//! use today (elliptic curves, RSA) are broken by a large quantum computer, and the standards
//! bodies have set dates after which they are deprecated and then disallowed. So trust is
//! never only "is this key pinned": it is also "is this algorithm still one to stand on, and
//! if not, what is the next step away from it". This table is that knowledge, kept in one
//! place and versioned with provable: a machine that follows provable gets a newer table
//! with a newer provable, and the audit and the gate say what the table says, each time.
//!
//! A migration never breaks what verifies today. It goes by steps, each one safe by itself:
//! pin the new key beside the old one, sign with the new one, and only when every verifier
//! pins the new one, drop the old. [`migration`] says which step a list of pinned keys is at.

use crate::base64::unbase64;

/// How an algorithm stands against a quantum computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    /// Secure against one as far as is known, by itself or together with a classical
    /// algorithm (a hybrid: broken only if both are).
    PostQuantum,
    /// Broken by one: to be moved away from.
    Classical,
    /// Not an algorithm this table knows.
    Unknown,
}

impl Standing {
    pub fn said(self) -> &'static str {
        match self {
            Standing::PostQuantum => "post-quantum",
            Standing::Classical => "quantum-vulnerable",
            Standing::Unknown => "unknown",
        }
    }
}

/// What a key is used for: what can replace it depends on what must read its signatures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    /// A channel's commit, signed as Git signs one with an SSH key and verified by Git.
    Channel,
    /// A path in a binary cache, signed and verified by Nix.
    Build,
}

/// The SSH signature that is a hybrid of ML-DSA-44 and Ed25519: what OpenSSH 10.6 and later
/// make and verify, and so what Git signs a commit with.
pub const SSH_POST_QUANTUM: &str = "ssh-mldsa44-ed25519";

/// ML-DSA-65 (FIPS 204), as a key that co-signs: a channel that pins one is signed by it as
/// well as by an SSH key, and what follows it requires both signatures. Hardware holds
/// such keys where it holds no post-quantum SSH key, so a channel so signed stands on a key
/// that cannot be read and on one that a quantum computer cannot forge, at once.
pub const COSIGN: &str = "mldsa65";

/// The key of a [`COSIGN`] line (`mldsa65 <base64>`), in base64; none for any other line.
pub fn cosign_key(line: &str) -> Option<&str> {
    let mut words = line.split_whitespace();
    words.next().filter(|algorithm| *algorithm == COSIGN)?;
    words.next()
}

/// A public key line without its comment: its algorithm and its key.
pub fn bare(line: &str) -> String {
    line.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
}

/// Where `algorithm` stands: a key type as an SSH public key line names it, or what
/// provable calls a Nix signing key.
pub fn standing(algorithm: &str) -> Standing {
    let name = algorithm.split_whitespace().next().unwrap_or_default();
    match name {
        SSH_POST_QUANTUM | COSIGN => Standing::PostQuantum,
        "ssh-ed25519" | "ssh-rsa" | "ssh-dss" | "ed25519" => Standing::Classical,
        _ if name.starts_with("ecdsa-sha2-")
            || name.starts_with("rsa-sha2-")
            || name.starts_with("sk-ecdsa-")
            || name.starts_with("sk-ssh-ed25519") =>
        {
            Standing::Classical
        }
        _ => Standing::Unknown,
    }
}

/// What can replace a quantum-vulnerable key on `surface` today, or why nothing can yet.
pub fn replacement(surface: Surface) -> Result<&'static str, &'static str> {
    match surface {
        Surface::Channel => Ok(SSH_POST_QUANTUM),
        Surface::Build => Err(
            "Nix signs and verifies a binary cache with Ed25519 alone; a post-quantum signature for it is proposed and not released",
        ),
    }
}

/// Where the keys pinned for one use are on the way to post-quantum, and the next step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Migration {
    /// Every pinned key is post-quantum: nothing to do.
    Done,
    /// Only quantum-vulnerable keys are pinned, and one can be added beside them.
    Add { algorithm: &'static str },
    /// A post-quantum key is pinned beside quantum-vulnerable ones: sign with it, and when
    /// every verifier pins it, drop the others.
    Drop { vulnerable: Vec<String> },
    /// Only quantum-vulnerable keys are pinned, and nothing can replace them yet.
    Waiting { why: &'static str },
    /// No key is pinned.
    Unpinned,
}

/// The step the keys of `algorithms`, pinned for `surface`, are at.
pub fn migration(surface: Surface, algorithms: &[String]) -> Migration {
    if algorithms.is_empty() {
        return Migration::Unpinned;
    }
    let vulnerable: Vec<String> = algorithms
        .iter()
        .filter(|algorithm| standing(algorithm) != Standing::PostQuantum)
        .cloned()
        .collect();
    // A co-signing key is required beside the others, not in their place: what is signed
    // by both is forged only by breaking both.
    let cosigned = surface == Surface::Channel && algorithms.iter().any(|algorithm| algorithm == COSIGN);
    if vulnerable.is_empty() || cosigned {
        return Migration::Done;
    }
    if vulnerable.len() < algorithms.len() {
        return Migration::Drop { vulnerable };
    }
    match replacement(surface) {
        Ok(algorithm) => Migration::Add { algorithm },
        Err(why) => Migration::Waiting { why },
    }
}

impl Migration {
    /// What to do next, for the keys `list` names; nothing when there is nothing to do.
    pub fn next(&self, list: &str) -> Option<String> {
        match self {
            Migration::Done => None,
            // No key at all is worse than an old one: whoever can write the ref moves the channel.
            Migration::Unpinned => Some(format!(
                "{list} pins no key, so the channel is published unsigned: whoever can write its ref can move it, and a follower cannot tell. Make a key this machine's hardware holds (provable authority make-key), name its authority as the target's channelAuthority, and pin its public key in {list} and in each follower's signedBy; then a post-quantum co-signer beside it (provable authority make-key --algorithm {COSIGN}, the target's channelCosigner)"
            )),
            Migration::Add { algorithm } => Some(format!(
                "{list} pins only quantum-vulnerable keys. Step 1 of 3, where this machine's hardware holds ML-DSA keys: make one (provable authority make-key --algorithm {COSIGN}), name its authority as the target's channelCosigner, and add its public key to {list} and to each follower's signedBy; the channel is then signed by both keys and a follower requires both, which is the end of it. Without such hardware: make a key of {algorithm} (ssh-keygen -t {}, with OpenSSH 10.6 or later), keep it sealed to this machine (provable authority seal), and add its public key to {list} beside the present one and to each follower's signedBy. Nothing that verifies today stops verifying",
                algorithm.trim_start_matches("ssh-")
            )),
            Migration::Drop { vulnerable } => Some(format!(
                "{list} pins a post-quantum key beside {}. Step 2 of 3: sign with the post-quantum key. Step 3: once every follower's signedBy has it, remove the others from {list} and from signedBy",
                vulnerable.join(", ")
            )),
            Migration::Waiting { why } => Some(format!(
                "{list} pins only quantum-vulnerable keys, and nothing can replace them yet: {why}. Nothing to do now; a provable that knows of a replacement will say so here"
            )),
        }
    }
}

/// Whether `signature` is the ML-DSA-65 signature of `message` by the key `public` (both
/// base64, the key as its line has it and the signature as it was made).
///
/// Judged here, by code that is part of provable and fixed when it is built (the `ml-dsa`
/// crate, FIPS 204): no program found on `PATH` has a say. It was once the `openssl` a
/// session happened to have, and a session with another library by that name could read no
/// such key, which was then taken for every signature failing (time to explain, case 28).
/// The tests sign with OpenSSL and check here, so the two implementations are held to each
/// other. An error is a key that is no ML-DSA-65 key; a signature that is no signature of
/// that kind does not verify.
pub fn verifies(public: &str, message: &[u8], signature: &str) -> Result<bool, String> {
    use ml_dsa::signature::Verifier as _;
    use ml_dsa::{EncodedSignature, EncodedVerifyingKey, MlDsa65, Signature, VerifyingKey};
    let key = unbase64(public)?;
    let key = EncodedVerifyingKey::<MlDsa65>::try_from(&key[..])
        .map_err(|_| format!("a key of {} bytes is not an ML-DSA-65 public key", key.len()))?;
    let key = VerifyingKey::<MlDsa65>::decode(&key);
    let signature = unbase64(signature)?;
    let Ok(signature) = EncodedSignature::<MlDsa65>::try_from(&signature[..]) else {
        return Ok(false);
    };
    Ok(Signature::<MlDsa65>::decode(&signature).is_some_and(|signature| key.verify(message, &signature).is_ok()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_of_pinned_keys_is_at_one_step_of_its_migration() {
        let keys = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        assert_eq!(standing("ecdsa-sha2-nistp256 AAAA comment"), Standing::Classical);
        assert_eq!(standing("ssh-ed25519"), Standing::Classical);
        assert_eq!(standing("ed25519 (a Nix signing key)"), Standing::Classical);
        assert_eq!(standing(SSH_POST_QUANTUM), Standing::PostQuantum);
        assert_eq!(standing("something-new"), Standing::Unknown);

        // Only a vulnerable key: add the new one beside it, where one exists.
        let first = migration(Surface::Channel, &keys(&["ecdsa-sha2-nistp256"]));
        assert_eq!(
            first,
            Migration::Add {
                algorithm: SSH_POST_QUANTUM
            }
        );
        let said = first.next("channelKeys").unwrap();
        assert!(
            said.contains("Step 1 of 3") && said.contains("ssh-keygen -t mldsa44-ed25519"),
            "{said}"
        );
        // Both: sign with the new one, then drop the old.
        let second = migration(Surface::Channel, &keys(&["ecdsa-sha2-nistp256", SSH_POST_QUANTUM]));
        assert!(matches!(&second, Migration::Drop { vulnerable } if vulnerable == &keys(&["ecdsa-sha2-nistp256"])));
        assert!(second.next("channelKeys").unwrap().contains("Step 2 of 3"));
        // Only the new one: done, and nothing said.
        let done = migration(Surface::Channel, &keys(&[SSH_POST_QUANTUM]));
        assert_eq!((done.clone(), done.next("channelKeys")), (Migration::Done, None));
        // A build's key has nothing to move to yet, and says why.
        let waiting = migration(Surface::Build, &keys(&["ed25519 (a Nix signing key)"]));
        assert!(matches!(waiting, Migration::Waiting { .. }));
        assert!(waiting.next("publicKeys").unwrap().contains("Nothing to do now"));
        // An algorithm the table does not know is not taken for a safe one.
        assert!(matches!(
            migration(Surface::Channel, &keys(&["something-new"])),
            Migration::Add { .. }
        ));
        assert_eq!(migration(Surface::Channel, &[]), Migration::Unpinned);
        // A channel with no key is said to be unsigned, and what to do.
        let unsigned = Migration::Unpinned.next("channelKeys").unwrap();
        assert!(
            unsigned.contains("published unsigned") && unsigned.contains("channelAuthority"),
            "{unsigned}"
        );
        // A co-signing key beside a vulnerable one is the end: both sign, and both are required.
        assert_eq!(
            migration(Surface::Channel, &keys(&["ecdsa-sha2-nistp256", COSIGN])),
            Migration::Done
        );
        assert_eq!(standing("mldsa65 AAAA"), Standing::PostQuantum);
    }
}
