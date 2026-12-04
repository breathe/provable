//! A secret a vault keeps, had with a credential minted for the one use.
//!
//! The `vault` form of a route. Nothing of it is on this machine but where it is: a small
//! file naming the vault and the secret. To have the secret, the route's parent, a key the
//! machine's hardware holds, signs a token that says who this machine is and lives for a
//! few minutes; the vault's identity service exchanges it for an access token of its own;
//! and that token reads the secret. No key and no secret lies in a file between uses, and
//! the chain is real: the secret is had from the parent, by an exchange.
//!
//! The first vault is Google Cloud's: its Security Token Service takes the signed token
//! (workload identity federation, with the hardware key's public half given to the
//! provider beforehand, see [`jwk`]), and Secret Manager gives the secret. Three requests'
//! worth of protocol, spoken here: no cloud command or library. They are sent with `curl`,
//! one request each, never retried; a token goes to it on standard input, not as an
//! argument.

use crate::hardware::Helper;
use serde::Deserialize;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

/// How long the token the hardware key signs is good for: long enough for one exchange.
const TOKEN_SECONDS: u64 = 300;

/// What a `vault` route keeps on a machine: `provable.vault.v1`. It holds no secret.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    pub schema: String,
    /// The kind of vault: `gcp-secret-manager`.
    pub kind: String,
    /// Who the token says signed it: the issuer the vault's provider was told to expect.
    pub issuer: String,
    /// Who this machine is, to the vault: the token's subject, which the secret is granted to.
    pub subject: String,
    /// The provider that takes the token:
    /// `//iam.googleapis.com/projects/<number>/locations/global/workloadIdentityPools/<pool>/providers/<provider>`.
    pub audience: String,
    /// The secret: `projects/<project>/secrets/<name>/versions/<version or latest>`.
    pub secret: String,
    /// Where the token is exchanged, when not the vault's own address (a test's server).
    #[serde(default)]
    pub token_endpoint: Option<String>,
    /// Where secrets are read, when not the vault's own address.
    #[serde(default)]
    pub secrets_endpoint: Option<String>,
}

impl Kept {
    /// What `file` says is kept, refused unless it is a vault this provable knows.
    pub fn read(file: &Path) -> Result<Kept, String> {
        let said = |error: String| format!("{}: {error}", file.display());
        let bytes = std::fs::read(file).map_err(|e| said(e.to_string()))?;
        let kept: Kept = serde_json::from_slice(&bytes).map_err(|e| said(e.to_string()))?;
        if kept.schema != "provable.vault.v1" {
            return Err(said(format!("is {:?}, not provable.vault.v1", kept.schema)));
        }
        if kept.kind != "gcp-secret-manager" {
            return Err(said(format!(
                "names a vault of the kind {:?}; this provable knows gcp-secret-manager",
                kept.kind
            )));
        }
        Ok(kept)
    }

    /// The vault and the secret, for a record: where, never what.
    pub fn named(&self) -> String {
        format!("{} {}", self.kind, self.secret)
    }
}

const URL_SAFE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// `bytes` in base64 as a URL carries it, unpadded: how a token's parts are written.
pub fn base64url(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..=chunk.len() {
            out.push(URL_SAFE[(n >> (18 - 6 * i) & 63) as usize] as char);
        }
    }
    out
}

/// The bytes `text` is the base64 of, in either alphabet, padded or not.
pub fn unbase64(text: &str) -> Result<Vec<u8>, String> {
    let mut out = vec![];
    let (mut bits, mut held) = (0u32, 0u32);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return Err(format!("{:?} is not base64", c as char)),
        };
        held = held << 6 | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits & 0xff) as u8);
        }
    }
    Ok(out)
}

/// The point of an `ecdsa-sha2-nistp256` public key line: `x` and `y`, 32 bytes each.
fn point(public: &str) -> Result<([u8; 32], [u8; 32]), String> {
    let wrong = || format!("{public:?} is not an ecdsa-sha2-nistp256 public key line");
    let mut fields = public.split_whitespace();
    if fields.next() != Some("ecdsa-sha2-nistp256") {
        return Err(wrong());
    }
    let blob = unbase64(fields.next().ok_or_else(wrong)?)?;
    // The last 65 bytes: 4, then the two coordinates.
    let tail = blob.len().checked_sub(65).map(|at| &blob[at..]).ok_or_else(wrong)?;
    if tail[0] != 4 {
        return Err(wrong());
    }
    let (mut x, mut y) = ([0u8; 32], [0u8; 32]);
    x.copy_from_slice(&tail[1..33]);
    y.copy_from_slice(&tail[33..65]);
    Ok((x, y))
}

/// What names a key in a token and in the set of keys a provider is given: the first half
/// of the SHA-256 of its public key line's key, in hex.
pub fn key_id(public: &str) -> String {
    use sha2::Digest as _;
    let key = public.split_whitespace().nth(1).unwrap_or_default();
    sha2::Sha256::digest(key.as_bytes())
        .iter()
        .take(16)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The key of the SSH public key line `public` as a JSON Web Key: what a vault's provider
/// is given, once, to know this machine's tokens by.
pub fn jwk(public: &str) -> Result<serde_json::Value, String> {
    let (x, y) = point(public)?;
    Ok(serde_json::json!({
        "kty": "EC", "crv": "P-256", "alg": "ES256", "use": "sig",
        "kid": key_id(public), "x": base64url(&x), "y": base64url(&y),
    }))
}

/// A token saying this machine is `kept.subject`, for `kept.audience`'s provider, from
/// `now` for a few minutes, signed by the hardware key `handle` names: a JSON Web Token,
/// ES256, which is what that key's `sign` gives.
pub fn token(helper: &Helper, handle: &Path, kept: &Kept, now: u64) -> Result<String, String> {
    let public = helper.public(handle)?;
    let header = serde_json::json!({ "alg": "ES256", "typ": "JWT", "kid": key_id(&public) });
    let claims = serde_json::json!({
        "iss": kept.issuer,
        "sub": kept.subject,
        "aud": format!("https:{}", kept.audience),
        "iat": now,
        "exp": now + TOKEN_SECONDS,
    });
    let signed = format!(
        "{}.{}",
        base64url(header.to_string().as_bytes()),
        base64url(claims.to_string().as_bytes())
    );
    let signature = helper.sign(handle, signed.as_bytes())?;
    Ok(format!("{signed}.{}", base64url(&signature)))
}

/// One request with `curl`, told what to do on its standard input (`config`), so that no
/// token is an argument. The answer's body, or what failed with the status and the body.
fn request(what: &str, config: &str) -> Result<Vec<u8>, String> {
    let mut child = Command::new("curl")
        .args(["--silent", "--show-error", "--max-time", "30", "--config", "-"])
        .args(["--write-out", "\n%{http_code}"])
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
    let at = output.stdout.iter().rposition(|b| *b == b'\n').unwrap_or(0);
    let (body, status) = output.stdout.split_at(at);
    let status = String::from_utf8_lossy(status).trim().to_owned();
    if status != "200" {
        // What the service said, cut short: it names the reason, and holds no secret.
        let said: String = String::from_utf8_lossy(body).chars().take(600).collect();
        // A provider that was given its keys, asked about a token whose key is not among
        // them, says it could not reach the issuer: which reads as a fault of the network.
        let hint = if said.contains("Error connecting to the given credential's issuer") {
            " (a provider that was given its keys answers this for a token whose key it was not given: give it this machine's key, which provable authority jwk prints)"
        } else {
            ""
        };
        return Err(format!("{what}: answered {status}: {}{hint}", said.trim()));
    }
    Ok(body.to_vec())
}

/// A value inside a `curl` configuration's double quotes.
fn quoted(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

/// A value as a form's field carries it.
fn form(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The secret `kept` names, had by the hardware key `handle`: one token signed, one
/// exchange, one read. Each failure says which step, and what the service answered.
pub fn secret(helper: &Helper, handle: &Path, kept: &Kept) -> Result<Vec<u8>, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let token = token(helper, handle, kept, now)?;
    let fields = [
        ("grant_type", "urn:ietf:params:oauth:grant-type:token-exchange"),
        ("audience", kept.audience.as_str()),
        ("scope", "https://www.googleapis.com/auth/cloud-platform"),
        ("requested_token_type", "urn:ietf:params:oauth:token-type:access_token"),
        ("subject_token_type", "urn:ietf:params:oauth:token-type:jwt"),
        ("subject_token", token.as_str()),
    ];
    let body: Vec<String> = fields
        .iter()
        .map(|(name, value)| format!("{name}={}", form(value)))
        .collect();
    let exchange = kept
        .token_endpoint
        .as_deref()
        .unwrap_or("https://sts.googleapis.com/v1/token");
    let answered = request(
        "exchanging this machine's token for the vault's",
        &format!(
            "url = \"{}\"\nrequest = \"POST\"\nheader = \"Content-Type: application/x-www-form-urlencoded\"\ndata = \"{}\"\n",
            quoted(exchange),
            quoted(&body.join("&"))
        ),
    )?;
    let answered: serde_json::Value =
        serde_json::from_slice(&answered).map_err(|e| format!("the vault's answer to the exchange: {e}"))?;
    let access = answered["access_token"]
        .as_str()
        .ok_or("the vault's answer to the exchange holds no access_token")?;
    let secrets = kept
        .secrets_endpoint
        .as_deref()
        .unwrap_or("https://secretmanager.googleapis.com/v1");
    let read = request(
        &format!("reading {}", kept.secret),
        &format!(
            "url = \"{}/{}:access\"\nheader = \"Authorization: Bearer {}\"\n",
            quoted(secrets.trim_end_matches('/')),
            quoted(&kept.secret),
            quoted(access)
        ),
    )?;
    let read: serde_json::Value =
        serde_json::from_slice(&read).map_err(|e| format!("the vault's answer for {}: {e}", kept.secret))?;
    let data = read["payload"]["data"]
        .as_str()
        .ok_or(format!("the vault's answer for {} holds no payload", kept.secret))?;
    unbase64(data)
}
