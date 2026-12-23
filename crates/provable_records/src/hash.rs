//! What names a thing by what it holds, as text.

use sha2::{Digest as _, Sha256};

/// `bytes` in lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The SHA-256 of `bytes`, in lower-case hex.
pub fn hash(bytes: impl AsRef<[u8]>) -> String {
    hex(&Sha256::digest(bytes))
}

/// A short, stable name for `text`: the first 16 hex digits of its SHA-256.
pub fn digest(text: &str) -> String {
    hex(&Sha256::digest(text)[..8])
}
