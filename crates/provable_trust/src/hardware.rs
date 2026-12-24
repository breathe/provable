//! Keys a machine's hardware holds, through the machine's helper program, and the SSH
//! signature format around what such a key signs.
//!
//! The helper (for the Mac, `hardware/enclave_key.swift`) speaks to the hardware: it makes a
//! key and gives its handle, prints a handle's public key, signs bytes with it, and seals
//! and opens a secret. A handle is a file that is useless on any other machine. The key
//! signs with ECDSA over NIST P-256 and SHA-256 and gives the raw signature, `r` then `s`.

use sha2::{Digest, Sha512};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A machine's helper program.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(transparent)]
pub struct Helper {
    pub program: PathBuf,
}

/// A key this machine's hardware holds: the helper that asks it, and the file of its handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub helper: Helper,
    pub handle: PathBuf,
}

impl Key {
    /// Its public key line: the algorithm, and the key in base64.
    pub fn public(&self) -> Result<String, String> {
        self.helper.public(&self.handle)
    }

    /// Its public key in base64, when it is a key of `algorithm`.
    pub fn public_of(&self, algorithm: &str) -> Result<String, String> {
        let line = self.public()?;
        let mut words = line.split_whitespace();
        match (words.next(), words.next()) {
            (Some(own), Some(public)) if own == algorithm => Ok(public.to_owned()),
            (own, _) => Err(format!(
                "the key {} is {:?}, and only an {algorithm} key signs this (provable authority make-key --algorithm {algorithm})",
                self.handle.display(),
                own.unwrap_or_default()
            )),
        }
    }

    /// Its signature of `bytes` ([`Helper::sign_bytes`]).
    pub fn sign(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        self.helper.sign_bytes(&self.handle, bytes)
    }

    /// As [`Key::sign`], saying `reason` to its holder when it asks for their presence.
    pub fn sign_saying(&self, bytes: &[u8], reason: &str) -> Result<Vec<u8>, String> {
        self.helper.sign_bytes_saying(&self.handle, bytes, reason)
    }

    /// Whether it asks for its holder's presence at each signature.
    pub fn asks_presence(&self) -> bool {
        asks_presence(&self.handle)
    }
}

impl Helper {
    fn run(&self, arguments: &[&std::ffi::OsStr], input: &[u8]) -> Result<Vec<u8>, String> {
        let said = || format!("{} {}", self.program.display(), arguments[0].to_string_lossy());
        let mut child = Command::new(&self.program)
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{}: {e}", said()))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input).map_err(|e| format!("{}: {e}", said()))?;
        }
        let output = child.wait_with_output().map_err(|e| format!("{}: {e}", said()))?;
        if !output.status.success() {
            return Err(format!(
                "{} ended with {}: {}",
                said(),
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(output.stdout)
    }

    /// The SSH public key line of the key `handle` names.
    pub fn public(&self, handle: &Path) -> Result<String, String> {
        let line = self.run(&["public".as_ref(), handle.as_os_str()], b"")?;
        Ok(String::from_utf8_lossy(&line).trim().to_owned())
    }

    /// The signature of the key `handle` names over `bytes`, as the helper gives it for
    /// that key's kind: for an ML-DSA key, the ML-DSA signature of the bytes themselves.
    pub fn sign_bytes(&self, handle: &Path, bytes: &[u8]) -> Result<Vec<u8>, String> {
        self.run(&["sign".as_ref(), handle.as_os_str()], bytes)
    }

    /// As [`Helper::sign_bytes`], saying `reason` to the key's holder when the key asks for
    /// their presence (`asks_presence`): the words of the prompt, which name what the
    /// signature approves. A key that does not ask signs as it would.
    pub fn sign_bytes_saying(&self, handle: &Path, bytes: &[u8], reason: &str) -> Result<Vec<u8>, String> {
        self.run(&["sign".as_ref(), handle.as_os_str(), reason.as_ref()], bytes)
    }

    /// A new key of `algorithm` that the hardware holds: its handle and its public key line.
    pub fn make_key_of(&self, algorithm: &str) -> Result<(String, String), String> {
        self.make(&[algorithm])
    }

    /// As [`Helper::make_key_of`], a key that signs only once its holder is present, at each
    /// signature (Touch ID on the Mac).
    pub fn make_key_asking(&self, algorithm: &str) -> Result<(String, String), String> {
        self.make(&[algorithm, "presence"])
    }

    fn make(&self, words: &[&str]) -> Result<(String, String), String> {
        let words = [&["make-key"], words].concat();
        let arguments: Vec<&std::ffi::OsStr> = words.iter().map(std::ffi::OsStr::new).collect();
        let made = self.run(&arguments, b"")?;
        let said = || format!("{} {}", self.program.display(), words.join(" "));
        let made: serde_json::Value = serde_json::from_slice(&made).map_err(|e| format!("{}: {e}", said()))?;
        match (made["handle"].as_str(), made["public"].as_str()) {
            (Some(handle), Some(public)) => Ok((handle.to_owned(), public.to_owned())),
            _ => Err(format!("{} gave no handle and public key", said())),
        }
    }

    /// The raw signature, `r` then `s`, of the key `handle` names over `bytes`.
    pub fn sign(&self, handle: &Path, bytes: &[u8]) -> Result<[u8; 64], String> {
        let raw = self.run(&["sign".as_ref(), handle.as_os_str()], bytes)?;
        <[u8; 64]>::try_from(raw.as_slice()).map_err(|_| {
            format!(
                "{} sign gave {} bytes, not the 64 of a P-256 signature",
                self.program.display(),
                raw.len()
            )
        })
    }

    /// The secret the sealed box `sealed` holds.
    pub fn open(&self, sealed: &Path) -> Result<Vec<u8>, String> {
        self.run(&["open".as_ref(), sealed.as_os_str()], b"")
    }

    /// `secret` sealed to this machine's hardware: a box only it can open.
    pub fn seal(&self, secret: &[u8]) -> Result<Vec<u8>, String> {
        self.run(&["seal".as_ref()], secret)
    }

    /// A new key the hardware holds: its handle, to keep in a file, and its SSH public key
    /// line.
    pub fn make_key(&self) -> Result<(String, String), String> {
        self.make(&[])
    }

    /// An SSH signature of `message` in `namespace` by the key `handle` names, armored, as
    /// `ssh-keygen -Y sign` writes one and `ssh-keygen -Y verify` and Git accept it.
    pub fn ssh_signature(&self, handle: &Path, namespace: &str, message: &[u8]) -> Result<String, String> {
        let public = self.public(handle)?;
        let raw = self.sign(handle, &signed_data(namespace, message))?;
        armor(&public, namespace, &raw)
    }
}

/// Whether the key the handle file `handle` names asks for its holder's presence at each
/// signature: its handle says so (`mldsa65-presence:`).
pub fn asks_presence(handle: &Path) -> bool {
    std::fs::read_to_string(handle).is_ok_and(|text| text.trim_start().starts_with("mldsa65-presence:"))
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `bytes` in base64, padded.
pub fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The bytes `text` is the base64 of; none when a character of it is no base64.
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut n, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|c| *c != b'=') {
        n = n << 6 | ALPHABET.iter().position(|a| *a == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
            n &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// `bytes` with its length before it, as SSH writes a string.
fn string(bytes: &[u8]) -> Vec<u8> {
    let mut out = (bytes.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(bytes);
    out
}

/// A big-endian number as SSH writes one: no leading zeros, and a zero byte before a top bit.
fn mpint(bytes: &[u8]) -> Vec<u8> {
    let start = bytes.iter().position(|b| *b != 0).unwrap_or(bytes.len());
    let mut number = vec![];
    if bytes.get(start).is_some_and(|b| b & 0x80 != 0) {
        number.push(0);
    }
    number.extend_from_slice(&bytes[start..]);
    string(&number)
}

/// What the key signs for `message` in `namespace`: the format's preamble and the message's
/// SHA-512, not the message itself.
pub fn signed_data(namespace: &str, message: &[u8]) -> Vec<u8> {
    let mut out = b"SSHSIG".to_vec();
    out.extend(string(namespace.as_bytes()));
    out.extend(string(b""));
    out.extend(string(b"sha512"));
    out.extend(string(&Sha512::digest(message)));
    out
}

/// The armored SSH signature that holds `raw`, a P-256 signature (`r` then `s`) by the key
/// whose SSH public key line is `public`, over [`signed_data`] for `namespace`.
pub fn armor(public: &str, namespace: &str, raw: &[u8; 64]) -> Result<String, String> {
    let wrong = || format!("{public:?} is not an ecdsa-sha2-nistp256 public key line");
    let mut fields = public.split_whitespace();
    if fields.next() != Some("ecdsa-sha2-nistp256") {
        return Err(wrong());
    }
    let key = fields.next().and_then(unbase64).ok_or_else(wrong)?;
    let mut numbers = mpint(&raw[..32]);
    numbers.extend(mpint(&raw[32..]));
    let mut signature = string(b"ecdsa-sha2-nistp256");
    signature.extend(string(&numbers));
    let mut blob = b"SSHSIG".to_vec();
    blob.extend(1u32.to_be_bytes());
    blob.extend(string(&key));
    blob.extend(string(namespace.as_bytes()));
    blob.extend(string(b""));
    blob.extend(string(b"sha512"));
    blob.extend(string(&signature));
    let encoded = base64(&blob);
    let mut out = String::from("-----BEGIN SSH SIGNATURE-----\n");
    for line in encoded.as_bytes().chunks(70) {
        out.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
        out.push('\n');
    }
    out.push_str("-----END SSH SIGNATURE-----\n");
    Ok(out)
}

/// Keep `bytes` in the new file `out`, which only its owner can read: a handle or a sealed
/// box, made once. A file that is there is not written over.
pub fn keep(out: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(out)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(|e| format!("{}: {e}", out.display()))
}
