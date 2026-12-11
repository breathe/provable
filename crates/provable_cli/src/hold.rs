//! A deployment held until someone with a named authority approves it.
//!
//! A deploy command that will not act on its own says so: it exits [`HELD`] and names, in
//! its report, exactly what it would do (an `id` only it can read) and a line for a person.
//! The deployment is then held. Nothing calls the command again as the agent until
//! something authorizes that id, which is one of:
//!
//! - an **approval** of that one id, signed by a key the deployment pins (`approvedBy`);
//! - a **blessing**, signed the same way, of whatever the command says is within a scope
//!   it names, together with a **confirmation** of the id, which is not signed and records
//!   who looked.
//!
//! Both end: an approval within a day, a blessing within a week, and either at once when
//! the deployment is revoked. The next run then calls the command with the id in
//! [`APPROVED_VARIABLE`], and the command acts only if what it would do still has that id.
//!
//! The signature is ML-DSA-65, by the kind of key that co-signs a channel and signs a
//! shared pass. Everything here is a create-only record in the deployment's state folder:
//! `approvals/`, `confirmations/` and `revocations/`.

use crate::deploy::Deployment;
use provable_records::{DirectoryStore, Name, Schema};
use provable_steps::timestamp;
use provable_trust::algorithms::COSIGN;
use provable_trust::hardware::{Helper, base64};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The exit status a deploy command uses for "held": it will not act until this is approved.
pub const HELD: i32 = 77;
/// The variable that gives a deploy command the id it may act on.
pub const APPROVED_VARIABLE: &str = "PROVABLE_DEPLOY_APPROVED";
/// The longest an approval lasts, and the longest a blessing does, in seconds.
pub const APPROVAL_LIMIT: u64 = 86_400;
pub const BLESSING_LIMIT: u64 = 7 * 86_400;
const ID_BYTES: usize = 200;
const SUMMARY_BYTES: usize = 400;

/// What a deploy command says it is held for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hold {
    /// Exactly what the command would do, as only it can read.
    pub id: String,
    /// One line for a person.
    pub summary: String,
    /// The bounds the command judged it against, when it has any.
    #[serde(default)]
    pub scope: Option<String>,
    /// Whether what it would do is within those bounds.
    #[serde(default)]
    pub within_scope: bool,
}

/// Whether `text` can be an id or a scope: short, and of letters, digits and `. _ : -`.
pub fn is_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= ID_BYTES
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

impl Hold {
    /// The hold a command's report names under `held`, or why it names none.
    pub fn of(report: Option<&serde_json::Value>) -> Result<Hold, String> {
        let held = report
            .and_then(|report| report.get("held"))
            .ok_or("its report names nothing held (a `held` object with an `id` and a `summary`)")?;
        let id = held["id"].as_str().unwrap_or_default();
        if !is_id(id) {
            return Err(format!(
                "its report's held id {id:?} is not 1 to {ID_BYTES} letters, digits or . _ : -"
            ));
        }
        let scope = match held.get("scope").filter(|scope| !scope.is_null()) {
            None => None,
            Some(scope) => match scope.as_str().filter(|scope| is_id(scope)) {
                Some(scope) => Some(scope.to_owned()),
                None => {
                    return Err(format!(
                        "its report's held scope {scope} is not 1 to {ID_BYTES} letters, digits or . _ : -"
                    ));
                }
            },
        };
        let mut summary: String = held["summary"]
            .as_str()
            .unwrap_or_default()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned();
        if summary.len() > SUMMARY_BYTES {
            let mut end = SUMMARY_BYTES;
            while !summary.is_char_boundary(end) {
                end -= 1;
            }
            summary.truncate(end);
            summary.push('…');
        }
        Ok(Hold {
            id: id.to_owned(),
            summary,
            within_scope: scope.is_some() && held["within_scope"].as_bool().unwrap_or(false),
            scope,
        })
    }
}

/// The hold a deployment is under, for the path and command that were wanted when its
/// command said so: `held.json`, replaced whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    pub path: String,
    pub command: String,
    pub commit: String,
    #[serde(flatten)]
    pub hold: Hold,
    /// When the command first named this id.
    pub since: String,
    /// The deploy record of that run, under `records/`.
    pub record: String,
}

impl Held {
    /// Whether this hold is for what `wanted` wants now.
    pub fn is_for(&self, wanted: &Deployment) -> bool {
        self.path == wanted.path && self.command == wanted.command
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// Of one id, for one wanted path.
    Approval,
    /// Of whatever is within one scope, once someone confirms it.
    Blessing,
}

impl Kind {
    fn said(self) -> &'static str {
        match self {
            Kind::Approval => "approval",
            Kind::Blessing => "blessing",
        }
    }
}

/// An approval or a blessing: written once, never changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    pub kind: Kind,
    pub deployment: String,
    pub target: String,
    /// The wanted store path an approval is for; a blessing names none.
    pub path: Option<String>,
    /// The held id (an approval) or the scope (a blessing).
    pub covers: String,
    /// When it was signed and when it ends, in seconds since 1970.
    pub issued: u64,
    pub expires: u64,
    /// The signing key's algorithm: `mldsa65`.
    pub algorithm: String,
    /// The public key, in base64, as the key's line has it.
    pub public: String,
    /// The signature over [`Token::signed`], in base64.
    pub signature: String,
}

impl Schema for Token {
    const SCHEMA: &'static str = "provable.deploy_approval.v1";
}

impl Token {
    /// What the signature is over: every other field but the key, each on a line.
    pub fn signed(&self) -> Vec<u8> {
        format!(
            "provable-deploy-approval-v1\n{}\n{}\n{}\n{}\n{}\n{}\n{}\n",
            self.kind.said(),
            self.deployment,
            self.target,
            self.path.as_deref().unwrap_or("-"),
            self.covers,
            self.issued,
            self.expires
        )
        .into_bytes()
    }
}

/// That someone looked at what a held id would do: written once, not signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Confirmation {
    pub deployment: String,
    pub id: String,
    /// Who, as they named themselves.
    pub by: String,
    pub at: String,
}

impl Schema for Confirmation {
    const SCHEMA: &'static str = "provable.deploy_confirmation.v1";
}

/// Every approval and blessing of the deployment signed up to `at` is void.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revocation {
    pub deployment: String,
    /// Seconds since 1970.
    pub at: u64,
    pub by: String,
}

impl Schema for Revocation {
    const SCHEMA: &'static str = "provable.deploy_revocation.v1";
}

/// What authorizes a held id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Authorized {
    pub kind: Kind,
    /// The approval or blessing, under `approvals/`.
    pub token: String,
    /// The key that signed it, shortened.
    pub key: String,
    /// When it ends.
    pub expires: String,
    /// The confirmation a blessing needed, under `confirmations/`, and who gave it.
    pub confirmation: Option<String>,
    pub confirmed_by: Option<String>,
}

/// Whether anything authorizes a hold, and what was looked at that does not.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Authorization {
    pub by: Option<Authorized>,
    /// Why each approval or blessing that is not expired or revoked does not authorize it,
    /// or why none can.
    pub not: Vec<String>,
}

fn unix(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

fn at(seconds: u64) -> String {
    timestamp(UNIX_EPOCH + Duration::from_secs(seconds))
}

/// A key as it is shown: its first characters.
fn short(public: &str) -> String {
    format!("{}…", public.chars().take(16).collect::<String>())
}

/// The records of one kind under the deployment's folder, oldest first, with their files.
fn records<T: for<'de> Deserialize<'de> + Schema>(dir: &Path, kind: &str) -> Vec<(String, T)> {
    let mut files: Vec<PathBuf> = match fs::read_dir(dir.join(kind)) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect(),
        Err(_) => vec![],
    };
    files.sort();
    files
        .into_iter()
        .filter_map(|file| {
            let record = provable_records::decode(&fs::read(&file).ok()?).ok()?;
            Some((file.file_name()?.to_string_lossy().into_owned(), record))
        })
        .collect()
}

fn create<T: Serialize + Schema>(dir: &Path, kind: &str, record: &T) -> Result<String, String> {
    let file = format!("{}.json", crate::check::run_id(SystemTime::now()));
    let store = DirectoryStore::new(dir.join(kind));
    provable_records::create(&store, &Name::new(file.clone()).map_err(|e| e.to_string())?, record)
        .map_err(|e| e.to_string())?;
    Ok(file)
}

/// The keys a deployment pins for its approvals, as base64, or why one is not such a key.
fn pinned(wanted: &Deployment) -> Result<Vec<&str>, String> {
    wanted
        .approved_by
        .iter()
        .map(|line| {
            let mut words = line.split_whitespace();
            match (words.next(), words.next()) {
                (Some(algorithm), Some(key)) if algorithm == COSIGN => Ok(key),
                _ => Err(format!(
                    "the deployment's approvedBy pins {line:?}, which is not an {COSIGN} key (`{COSIGN} <base64>`)"
                )),
            }
        })
        .collect()
}

/// The records beside the tokens that bear on every one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Standing {
    /// When the newest revocation was made.
    pub revoked: Option<u64>,
    /// Whether someone confirmed the held id.
    pub confirmed: bool,
}

/// What one token is to a hold, its signature aside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Judged {
    /// Expired or revoked: nothing is said of it.
    Void,
    /// It does not authorize the hold: why.
    Not(String),
    /// It authorizes the hold if its signature verifies under the key it names.
    IfSigned,
}

/// Whether `token` authorizes `held` for `wanted` at `now` (seconds), given the pinned
/// `keys` and what stands beside it. It reads nothing: it is a function of the records it
/// is given. `proofs/hold.lean` states the same decision (`authorizes`) and proves what it
/// never does; a change here is a change there.
pub fn judged(keys: &[&str], wanted: &Deployment, held: &Held, standing: &Standing, now: u64, token: &Token) -> Judged {
    if token.expires <= now || standing.revoked.is_some_and(|revoked| token.issued <= revoked) {
        return Judged::Void;
    }
    let limit = match token.kind {
        Kind::Approval => APPROVAL_LIMIT,
        Kind::Blessing => BLESSING_LIMIT,
    };
    let not = |why: String| Judged::Not(why);
    if token.deployment != wanted.name || token.target != wanted.target {
        return not(format!("is for {} of {}", token.deployment, token.target));
    }
    if token.issued > now + 300 || token.expires.saturating_sub(token.issued) > limit {
        return not("is signed for a time no approval may have".into());
    }
    if token.algorithm != COSIGN || !keys.contains(&token.public.as_str()) {
        return not(format!(
            "is signed by {} {}, which the deployment's approvedBy does not pin",
            token.algorithm,
            short(&token.public)
        ));
    }
    match token.kind {
        Kind::Approval if token.covers != held.hold.id => not(format!(
            "is of {}, and what is held now is {}",
            token.covers, held.hold.id
        )),
        Kind::Approval if token.path.as_deref() != Some(held.path.as_str()) => not("is for another wanted path".into()),
        Kind::Blessing if held.hold.scope.as_deref() != Some(token.covers.as_str()) => not(format!(
            "is of the scope {}, and the command judged this against {}",
            token.covers,
            held.hold.scope.as_deref().unwrap_or("no scope")
        )),
        Kind::Blessing if !held.hold.within_scope => {
            not("covers only what is within its scope, and the command says this is not".into())
        }
        Kind::Blessing if !standing.confirmed => not(format!(
            "covers this once someone confirms it: provable deploy confirm {} --id {}",
            wanted.name, held.hold.id
        )),
        _ => Judged::IfSigned,
    }
}

/// What judges a signature: the public key, the message and the signature.
pub type Verifies = dyn Fn(&str, &[u8], &str) -> Result<bool, String>;

/// Whether anything in `dir` authorizes `held` for `wanted` at `now`. `verifies` judges a
/// signature (public key, message, signature); it is asked only of a token that would
/// authorize the hold were its signature good.
pub fn authorization(
    dir: &Path,
    wanted: &Deployment,
    held: &Held,
    now: SystemTime,
    verifies: &Verifies,
) -> Authorization {
    let mut found = Authorization::default();
    let keys = match pinned(wanted) {
        Ok(keys) if keys.is_empty() => {
            found.not.push(
                "the deployment pins no key that may approve (approvedBy), so nothing can authorize what it holds"
                    .into(),
            );
            return found;
        }
        Ok(keys) => keys,
        Err(why) => {
            found.not.push(why);
            return found;
        }
    };
    let now = unix(now);
    let confirmation = records::<Confirmation>(dir, "confirmations")
        .into_iter()
        .rev()
        .find(|(_, confirmation)| confirmation.id == held.hold.id);
    let standing = Standing {
        revoked: records::<Revocation>(dir, "revocations")
            .into_iter()
            .map(|(_, revocation)| revocation.at)
            .max(),
        confirmed: confirmation.is_some(),
    };
    // The newest first: the one a person just made is the one they mean.
    for (file, token) in records::<Token>(dir, "approvals").into_iter().rev() {
        let named = format!("approvals/{file} (a {}", token.kind.said());
        let mut why = match judged(&keys, wanted, held, &standing, now, &token) {
            Judged::Void => continue,
            Judged::Not(why) => Some(why),
            Judged::IfSigned => None,
        };
        if why.is_none() {
            match verifies(&token.public, &token.signed(), &token.signature) {
                Ok(true) => {}
                Ok(false) => why = Some("has a signature that does not verify".into()),
                Err(error) => why = Some(format!("could not be checked: {error}")),
            }
        }
        match why {
            Some(why) => found.not.push(format!("{named}) {why}")),
            None => {
                let confirmed = confirmation.filter(|_| token.kind == Kind::Blessing);
                found.by = Some(Authorized {
                    kind: token.kind,
                    token: file,
                    key: format!("{COSIGN} {}", short(&token.public)),
                    expires: at(token.expires),
                    confirmed_by: confirmed.as_ref().map(|(_, confirmation)| confirmation.by.clone()),
                    confirmation: confirmed.map(|(file, _)| file),
                });
                return found;
            }
        }
    }
    found
}

/// What signs an approval: a key the machine's hardware holds, by its authority's name.
pub struct Signing<'a> {
    /// The authority; none: the one the deployment names (`approveAuthority`).
    pub authority: Option<&'a str>,
    /// The machine's routes file; none: the deployment's, or what `PROVABLE_AUTHORITIES`
    /// holds or names.
    pub routes: Option<&'a str>,
}

fn sign(wanted: &Deployment, signing: &Signing, mut token: Token) -> Result<Token, String> {
    use provable_trust::Form;
    let authority = signing
        .authority
        .or(wanted.approve_authority.as_deref())
        .ok_or("no authority signs it: give --authority NAME, or declare the deployment's approveAuthority")?;
    let routes = crate::deploy::machine_routes(signing.routes.or(wanted.routes.as_deref()))?;
    let (helper, handle) = match (routes.check(authority), &routes.helper) {
        (Ok(had), Some(helper)) if had.form == Form::Hardware => (
            Helper {
                program: helper.clone(),
            },
            had.source,
        ),
        (Ok(had), _) => {
            return Err(format!(
                "the authority {authority:?} is {:?} on this machine: only a key the hardware holds signs an approval, through the routes' helper",
                had.form
            ));
        }
        (Err(refusal), _) => {
            return Err(format!(
                "the authority that signs it: {refusal}; name the machine's routes with --routes or PROVABLE_AUTHORITIES"
            ));
        }
    };
    let line = helper.public(&handle)?;
    let mut words = line.split_whitespace();
    let (algorithm, public) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
    if algorithm != COSIGN {
        return Err(format!(
            "the key of {authority:?} is {algorithm:?}: only an {COSIGN} key signs an approval (provable authority make-key --algorithm {COSIGN})"
        ));
    }
    if !pinned(wanted)?.contains(&public) {
        return Err(format!(
            "the key of {authority:?} ({COSIGN} {}) is not among the deployment's approvedBy, so its signature would authorize nothing",
            short(public)
        ));
    }
    token.algorithm = COSIGN.into();
    token.public = public.to_owned();
    // A key that asks for its holder's presence says to them what they approve: the system
    // writes it as "<program> is trying to <this>", so it is said as what is done.
    let reason = match token.kind {
        Kind::Approval => format!(
            "approve {} for deployment {} ({})",
            token.covers, token.deployment, token.target
        ),
        Kind::Blessing => format!(
            "bless {} for deployment {} ({}), for {} hours",
            token.covers,
            token.deployment,
            token.target,
            (token.expires - token.issued) / 3600
        ),
    };
    token.signature = base64(&helper.sign_bytes_saying(&handle, &token.signed(), &reason)?);
    Ok(token)
}

fn length(seconds: Option<u64>, limit: u64, what: &str) -> Result<u64, String> {
    match seconds {
        Some(0) => Err(format!("{what} for no time authorizes nothing")),
        Some(seconds) if seconds > limit => Err(format!(
            "{what} lasts at most {limit} seconds ({} hours); {seconds} was asked",
            limit / 3600
        )),
        Some(seconds) => Ok(seconds),
        None => Ok(limit),
    }
}

/// What a deployment's folder says is held for what is wanted now.
pub fn current(dir: &Path, wanted: &Deployment) -> Result<Option<Held>, String> {
    let held: Option<Held> = crate::deploy::read_json(&dir.join("held.json"))?;
    Ok(held.filter(|held| held.is_for(wanted)))
}

/// The hold `id` names, which must be the one the deployment is under now.
fn held_as(dir: &Path, wanted: &Deployment, id: &str) -> Result<Held, String> {
    match current(dir, wanted)? {
        Some(held) if held.hold.id == id => Ok(held),
        Some(held) => Err(format!(
            "{} is held for {} ({}), not for {id}",
            wanted.name, held.hold.id, held.hold.summary
        )),
        None => Err(format!(
            "{} is not held: its command has not said it waits for approval of what is wanted now",
            wanted.name
        )),
    }
}

/// Approve the id the deployment is held for, for `seconds` (a day when none, and at most).
/// Returns the approval's file and when it ends.
pub fn approve(
    dir: &Path,
    wanted: &Deployment,
    id: &str,
    seconds: Option<u64>,
    signing: &Signing,
) -> Result<(String, String, Held), String> {
    let held = held_as(dir, wanted, id)?;
    let issued = unix(SystemTime::now());
    let token = sign(
        wanted,
        signing,
        Token {
            kind: Kind::Approval,
            deployment: wanted.name.clone(),
            target: wanted.target.clone(),
            path: Some(wanted.path.clone()),
            covers: id.to_owned(),
            issued,
            expires: issued + length(seconds, APPROVAL_LIMIT, "an approval")?,
            algorithm: String::new(),
            public: String::new(),
            signature: String::new(),
        },
    )?;
    Ok((create(dir, "approvals", &token)?, at(token.expires), held))
}

/// Bless whatever the deployment's command says is within `scope`, for `seconds` (a week
/// when none, and at most). Returns the blessing's file and when it ends.
pub fn bless(
    dir: &Path,
    wanted: &Deployment,
    scope: &str,
    seconds: Option<u64>,
    signing: &Signing,
) -> Result<(String, String), String> {
    if !is_id(scope) {
        return Err(format!(
            "{scope:?} is not a scope: 1 to {ID_BYTES} letters, digits or . _ : -"
        ));
    }
    let issued = unix(SystemTime::now());
    let token = sign(
        wanted,
        signing,
        Token {
            kind: Kind::Blessing,
            deployment: wanted.name.clone(),
            target: wanted.target.clone(),
            path: None,
            covers: scope.to_owned(),
            issued,
            expires: issued + length(seconds, BLESSING_LIMIT, "a blessing")?,
            algorithm: String::new(),
            public: String::new(),
            signature: String::new(),
        },
    )?;
    Ok((create(dir, "approvals", &token)?, at(token.expires)))
}

/// Record that `by` looked at what the held `id` would do.
pub fn confirm(dir: &Path, wanted: &Deployment, id: &str, by: &str) -> Result<(String, Held), String> {
    let held = held_as(dir, wanted, id)?;
    let file = create(
        dir,
        "confirmations",
        &Confirmation {
            deployment: wanted.name.clone(),
            id: id.to_owned(),
            by: by.to_owned(),
            at: timestamp(SystemTime::now()),
        },
    )?;
    Ok((file, held))
}

/// Void every approval and blessing of the deployment signed so far. Returns how many
/// were still in force.
pub fn revoke(dir: &Path, wanted: &Deployment, by: &str) -> Result<usize, String> {
    let now = unix(SystemTime::now());
    let before = records::<Revocation>(dir, "revocations")
        .into_iter()
        .map(|(_, revocation)| revocation.at)
        .max();
    let live = records::<Token>(dir, "approvals")
        .into_iter()
        .filter(|(_, token)| token.expires > now && before.is_none_or(|before| token.issued > before))
        .count();
    create(
        dir,
        "revocations",
        &Revocation {
            deployment: wanted.name.clone(),
            at: now,
            by: by.to_owned(),
        },
    )?;
    Ok(live)
}
