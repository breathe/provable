//! What a vault keeps, had with a credential minted for the one use: a secret it gives, or
//! a token made with a key it signs with and never gives.
//!
//! The `vault` form of a route. Nothing of it is on this machine but where it is: a small
//! file naming the vault and what it keeps. To have it, the route's parent, a key the
//! machine's hardware holds, signs a token that says who this machine is and lives for a
//! few minutes; the vault's identity service exchanges it for an access token of its own;
//! and that token reads the secret, or has the vault's key sign. No key and no secret lies
//! in a file between uses, and the chain is real: what is had is had from the parent, by an
//! exchange.
//!
//! The first vault is Google Cloud's: its Security Token Service takes the signed token
//! (workload identity federation, with the hardware key's public half given to the
//! provider beforehand, see [`jwk`]), and Secret Manager gives the secret, or Cloud KMS
//! signs. A few requests' worth of protocol, spoken here: no cloud command or library. They
//! are sent with `curl`, one request each, never retried; a token goes to it on standard
//! input, not as an argument.
//!
//! What KMS signs is a GitHub App's own token ([`App`]), which GitHub exchanges for one
//! good for an hour and only where the app is installed. Whoever may ask the key to sign is
//! said by the vault's own grants, so which machine can act as which app is settled there,
//! and is ended there.

use crate::curl::quoted;
use crate::hardware::Helper;
use serde::Deserialize;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// How long the token the hardware key signs is good for: long enough for one exchange.
const TOKEN_SECONDS: u64 = 300;

/// What a `vault` route keeps on a machine: `provable.vault.v1`. It holds no secret.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    pub schema: String,
    /// The kind of vault: `gcp-secret-manager`, which gives a `secret`, or `gcp-kms`, which
    /// signs for an `app`.
    pub kind: String,
    /// Who the token says signed it: the issuer the vault's provider was told to expect.
    pub issuer: String,
    /// Who this machine is, to the vault: the token's subject, which the secret or the use
    /// of the key is granted to.
    pub subject: String,
    /// The provider that takes the token:
    /// `//iam.googleapis.com/projects/<number>/locations/global/workloadIdentityPools/<pool>/providers/<provider>`.
    pub audience: String,
    /// The secret: `projects/<project>/secrets/<name>/versions/<version or latest>`.
    #[serde(default)]
    pub secret: Option<String>,
    /// The GitHub App whose key the vault signs with.
    #[serde(default)]
    pub app: Option<App>,
    /// Where the token is exchanged, when not the vault's own address (a test's server).
    #[serde(default)]
    pub token_endpoint: Option<String>,
    /// Where secrets are read, when not the vault's own address.
    #[serde(default)]
    pub secrets_endpoint: Option<String>,
    /// Where the vault's keys sign, when not the vault's own address.
    #[serde(default)]
    pub keys_endpoint: Option<String>,
}

/// A GitHub App, and the part of what it may do that the token had is for.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    /// The app's client ID.
    pub client: String,
    /// The number of its installation on an account.
    pub installation: u64,
    /// The vault's key, which is the app's private key, imported:
    /// `projects/<project>/locations/<place>/keyRings/<ring>/cryptoKeys/<key>/cryptoKeyVersions/<version>`.
    pub key: String,
    /// The only repositories the token is for, by name without the owner. Absent: all the
    /// installation has.
    #[serde(default)]
    pub repositories: Option<Vec<String>>,
    /// The only permissions the token has (`{"contents": "write"}`). Absent: all the
    /// installation has.
    #[serde(default)]
    pub permissions: Option<std::collections::BTreeMap<String, String>>,
    /// Where GitHub is asked, when not its own address.
    #[serde(default)]
    pub endpoint: Option<String>,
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
        match (kept.kind.as_str(), &kept.secret, &kept.app) {
            ("gcp-secret-manager", Some(_), None) => Ok(kept),
            ("gcp-secret-manager", ..) => Err(said("a gcp-secret-manager names a secret, and no app".into())),
            ("gcp-kms", None, Some(app))
                if app.repositories.as_ref().is_some_and(|only| only.is_empty())
                    || app.permissions.as_ref().is_some_and(|only| only.is_empty()) =>
            {
                Err(said(
                    "names no repository or no permission: leave the list out for all the installation has".into(),
                ))
            }
            ("gcp-kms", None, Some(_)) => Ok(kept),
            ("gcp-kms", ..) => Err(said("a gcp-kms names an app, and no secret".into())),
            (kind, ..) => Err(said(format!(
                "names a vault of the kind {kind:?}; this provable knows gcp-secret-manager and gcp-kms"
            ))),
        }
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
    signed(&header, &claims, |said| helper.sign(handle, said).map(Vec::from))
}

/// The JSON Web Token of `header` and `claims`, with what `sign` gives over the two.
fn signed(
    header: &serde_json::Value,
    claims: &serde_json::Value,
    sign: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>,
) -> Result<String, String> {
    let part = |value: &serde_json::Value| base64url(value.to_string().as_bytes());
    let said = format!("{}.{}", part(header), part(claims));
    let signature = sign(said.as_bytes())?;
    Ok(format!("{said}.{}", base64url(&signature)))
}

/// What a service answered to what `config` asks, or what failed with the status and the
/// body.
fn request(what: &str, config: &str) -> Result<serde_json::Value, String> {
    let (status, body) = crate::curl::request(what, config)?;
    if !["200", "201"].contains(&status.as_str()) {
        // What the service said, cut short: it names the reason, and holds no secret.
        let said: String = String::from_utf8_lossy(&body).chars().take(600).collect();
        // A provider that was given its keys, asked about a token whose key is not among
        // them, says it could not reach the issuer: which reads as a fault of the network.
        let hint = if said.contains("Error connecting to the given credential's issuer") {
            " (a provider that was given its keys answers this for a token whose key it was not given: give it this machine's key, which provable authority jwk prints)"
        } else {
            ""
        };
        return Err(format!("{what}: answered {status}: {}{hint}", said.trim()));
    }
    serde_json::from_slice(&body).map_err(|e| format!("{what}: what was answered: {e}"))
}

/// The text `answer` holds at `place`, a JSON pointer.
fn held<'a>(what: &str, answer: &'a serde_json::Value, place: &str) -> Result<&'a str, String> {
    answer
        .pointer(place)
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| format!("{what}: what was answered holds no {place}"))
}

/// Post `body` to `url` as whoever holds `bearer`.
fn post(what: &str, url: &str, bearer: &str, body: &serde_json::Value) -> Result<serde_json::Value, String> {
    request(
        what,
        &format!(
            "url = \"{}\"\nrequest = \"POST\"\nheader = \"Authorization: Bearer {}\"\nheader = \"Content-Type: application/json\"\ndata = \"{}\"\n",
            quoted(url),
            quoted(bearer),
            quoted(&body.to_string())
        ),
    )
}

/// Where a service is asked: `other`, when a route names another address than its own.
fn address<'a>(other: &'a Option<String>, own: &'a str) -> &'a str {
    other.as_deref().unwrap_or(own).trim_end_matches('/')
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

/// What `kept` names, had by the hardware key `handle`: one token signed, one exchange, then
/// the secret read or the app's token made. Each failure says which step, and what the
/// service answered.
pub fn secret(helper: &Helper, handle: &Path, kept: &Kept) -> Result<Vec<u8>, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_secs();
    let access = access(kept, &token(helper, handle, kept, now)?)?;
    match (&kept.secret, &kept.app) {
        (Some(secret), _) => read(kept, secret, &access),
        (None, Some(app)) => app_token(kept, app, &access, now).map(String::into_bytes),
        (None, None) => Err("the vault's file names neither a secret nor an app".into()),
    }
}

/// The vault's own access token, for this machine's `token`.
fn access(kept: &Kept, token: &str) -> Result<String, String> {
    let what = "exchanging this machine's token for the vault's";
    let fields = [
        ("grant_type", "urn:ietf:params:oauth:grant-type:token-exchange"),
        ("audience", kept.audience.as_str()),
        ("scope", "https://www.googleapis.com/auth/cloud-platform"),
        ("requested_token_type", "urn:ietf:params:oauth:token-type:access_token"),
        ("subject_token_type", "urn:ietf:params:oauth:token-type:jwt"),
        ("subject_token", token),
    ];
    let body: Vec<String> = fields
        .iter()
        .map(|(name, value)| format!("{name}={}", form(value)))
        .collect();
    let answered = request(
        what,
        &format!(
            "url = \"{}\"\nrequest = \"POST\"\nheader = \"Content-Type: application/x-www-form-urlencoded\"\ndata = \"{}\"\n",
            quoted(address(&kept.token_endpoint, "https://sts.googleapis.com/v1/token")),
            quoted(&body.join("&"))
        ),
    )?;
    held(what, &answered, "/access_token").map(str::to_owned)
}

/// The secret of that name.
fn read(kept: &Kept, secret: &str, access: &str) -> Result<Vec<u8>, String> {
    let what = format!("reading {secret}");
    let answered = request(
        &what,
        &format!(
            "url = \"{}/{}:access\"\nheader = \"Authorization: Bearer {}\"\n",
            quoted(address(
                &kept.secrets_endpoint,
                "https://secretmanager.googleapis.com/v1"
            )),
            quoted(secret),
            quoted(access)
        ),
    )?;
    unbase64(held(&what, &answered, "/payload/data")?)
}

/// A token of `app` where it is installed, good for an hour: the vault's key signs the
/// app's own token (RS256), which GitHub exchanges.
fn app_token(kept: &Kept, app: &App, access: &str, now: u64) -> Result<String, String> {
    use sha2::Digest as _;
    let header = serde_json::json!({ "alg": "RS256", "typ": "JWT" });
    // Begun a minute ago, as GitHub asks, for a clock that is ahead of its own.
    let claims = serde_json::json!({ "iss": app.client, "iat": now - 60, "exp": now + TOKEN_SECONDS });
    let own = signed(&header, &claims, |said| {
        let what = format!("signing with {}", app.key);
        let keys = address(&kept.keys_endpoint, "https://cloudkms.googleapis.com/v1");
        let digest = base64url(&sha2::Sha256::digest(said));
        let asked = serde_json::json!({ "digest": { "sha256": digest } });
        let answered = post(&what, &format!("{keys}/{}:asymmetricSign", app.key), access, &asked)?;
        unbase64(held(&what, &answered, "/signature")?)
    })?;
    let what = format!("asking for a token of the app {}", app.client);
    let mut asked = serde_json::json!({});
    if let Some(only) = &app.repositories {
        asked["repositories"] = serde_json::json!(only);
    }
    if let Some(only) = &app.permissions {
        asked["permissions"] = serde_json::json!(only);
    }
    let github = address(&app.endpoint, "https://api.github.com");
    let url = format!("{github}/app/installations/{}/access_tokens", app.installation);
    let answered = post(&what, &url, &own, &asked)?;
    held(&what, &answered, "/token").map(str::to_owned)
}
