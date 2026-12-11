//! Root on a machine, approved by its owner's presence (docs/design.md, Root on a machine).
//!
//! A request names the act: the command's words, the machine, who asks, a nonce (its id)
//! and an end, minutes after it is made. It runs as root only when one of the keys the
//! machine pins (`approvedBy`, from its own declaration) signed for it: an approval of that
//! one request, or a grant of one of the machine's declared scopes that covers the command,
//! for at most the machine's limit. The keys are ones the owner's hardware holds and that
//! ask for their presence at each signature, so the prompt says what is approved. A
//! revocation voids every approval and grant signed before it.
//!
//! The root service ([`serve`]) holds root and is the only part that does: it keeps the
//! requests and what authorized them, decides each ([`decide`]), and runs an authorized
//! command once, without a shell, recording how it ended. Every record is create-only. What
//! may ask is whoever may reach its socket; asking authorizes nothing.

use provable_records::{DirectoryStore, Name, Schema};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// How long a request lasts at most: ten minutes.
pub const REQUEST_LIMIT: u64 = 600;
/// The only algorithm a root approval is signed with: ML-DSA-65.
pub const ALGORITHM: &str = "mldsa65";

/// What a machine declares of root on it (`provable.root`, written by its NixOS module).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    /// The machine's name, as a request names it.
    pub machine: String,
    /// The public keys (`mldsa65 <base64>`) whose signatures authorize root here.
    pub approved_by: Vec<String>,
    /// The scopes a grant may name, each its command patterns ([`matches`]).
    #[serde(default)]
    pub scopes: BTreeMap<String, Vec<String>>,
    /// The longest a grant may last, in seconds.
    pub grant_limit: u64,
}

impl Config {
    pub fn read(file: &Path) -> Result<Config, String> {
        let bytes = fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", file.display()))
    }

    /// The pinned keys, as their base64.
    fn pinned(&self) -> Vec<&str> {
        self.approved_by
            .iter()
            .filter_map(|line| line.strip_prefix(&format!("{ALGORITHM} ")))
            .map(str::trim)
            .collect()
    }
}

/// A request to run a command as root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// Its nonce: 32 hex digits, made at random by whoever asks.
    pub id: String,
    pub machine: String,
    pub command: Vec<String>,
    /// Who asks, as they name themselves: a person, or an agent's session.
    pub asked_by: String,
    /// When it was made and when it ends, in seconds since 1970.
    pub issued: u64,
    pub expires: u64,
}

impl Schema for Request {
    const SCHEMA: &'static str = "provable.root_request.v1";
}

impl Request {
    /// A request for `command` on `machine`, by `asked_by`, lasting [`REQUEST_LIMIT`].
    pub fn new(machine: &str, command: &[String], asked_by: &str) -> Result<Request, String> {
        let mut nonce = [0u8; 16];
        fs::File::open("/dev/urandom")
            .and_then(|mut random| std::io::Read::read_exact(&mut random, &mut nonce))
            .map_err(|e| format!("a nonce: {e}"))?;
        let issued = now();
        Ok(Request {
            id: nonce.iter().map(|b| format!("{b:02x}")).collect(),
            machine: machine.to_owned(),
            command: command.to_vec(),
            asked_by: asked_by.to_owned(),
            issued,
            expires: issued + REQUEST_LIMIT,
        })
    }

    /// What an approval's signature is over: each field on a line, the command as JSON.
    pub fn signed(&self) -> Vec<u8> {
        format!(
            "provable-root-approval-v1\n{}\n{}\n{}\n{}\n{}\n{}\n",
            self.id,
            self.machine,
            serde_json::to_string(&self.command).expect("words"),
            self.asked_by,
            self.issued,
            self.expires
        )
        .into_bytes()
    }

    /// The command as a person reads it.
    pub fn said(&self) -> String {
        self.command.join(" ")
    }
}

/// A key's signature over something, with the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Signed {
    pub algorithm: String,
    /// The public key, in base64.
    pub public: String,
    /// The signature, in base64.
    pub signature: String,
}

impl Signed {
    /// Whether it is a signature over `message` by one of `config`'s pinned keys.
    fn holds(&self, config: &Config, message: &[u8]) -> bool {
        self.algorithm == ALGORITHM
            && config.pinned().contains(&self.public.as_str())
            && crate::shared::verifies(&self.public, message, &self.signature).unwrap_or(false)
    }
}

/// An approval of one request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Approval {
    pub request: Request,
    /// When it was signed, in seconds since 1970.
    pub issued: u64,
    #[serde(flatten)]
    pub signed: Signed,
}

impl Schema for Approval {
    const SCHEMA: &'static str = "provable.root_approval.v1";
}

impl Approval {
    pub fn message(request: &Request, issued: u64) -> Vec<u8> {
        let mut message = request.signed();
        message.extend(format!("{issued}\n").into_bytes());
        message
    }
}

/// A grant of one of the machine's declared scopes, until it ends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub machine: String,
    pub scope: String,
    /// The only asker it covers; none: any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holder: Option<String>,
    pub issued: u64,
    pub expires: u64,
    #[serde(flatten)]
    pub signed: Signed,
}

impl Schema for Grant {
    const SCHEMA: &'static str = "provable.root_grant.v1";
}

impl Grant {
    pub fn message(machine: &str, scope: &str, holder: Option<&str>, issued: u64, expires: u64) -> Vec<u8> {
        format!(
            "provable-root-grant-v1\n{machine}\n{scope}\n{}\n{issued}\n{expires}\n",
            holder.unwrap_or("-")
        )
        .into_bytes()
    }
}

/// That every approval and grant signed before it is void.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revocation {
    pub machine: String,
    pub issued: u64,
    #[serde(flatten)]
    pub signed: Signed,
}

impl Schema for Revocation {
    const SCHEMA: &'static str = "provable.root_revocation.v1";
}

impl Revocation {
    pub fn message(machine: &str, issued: u64) -> Vec<u8> {
        format!("provable-root-revocation-v1\n{machine}\n{issued}\n").into_bytes()
    }
}

/// How a request's command ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ran {
    pub request: Request,
    /// What authorized it: `approval`, or `grant <its record>`.
    pub authorized_by: String,
    pub started: String,
    pub ended: String,
    /// Its exit code; none when a signal ended it or it could not start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Its output's log, and the end of it.
    pub log: String,
    pub tail: Vec<String>,
}

impl Schema for Ran {
    const SCHEMA: &'static str = "provable.root_run.v1";
}

/// Whether `command` matches `pattern`, word by word: `*` stands for any one word, and a
/// last `**` for any number of words, none included; every other word is itself.
pub fn matches(pattern: &str, command: &[String]) -> bool {
    let words: Vec<&str> = pattern.split_whitespace().collect();
    match words.split_last() {
        Some((&"**", before)) => {
            command.len() >= before.len() && before.iter().zip(command).all(|(p, w)| *p == "*" || p == w)
        }
        _ => words.len() == command.len() && words.iter().zip(command).all(|(p, w)| *p == "*" || p == w),
    }
}

/// What becomes of a request now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Authorized: by an approval of it, or by the grant this record names.
    Run { by: String },
    /// Nothing authorizes it yet.
    Wait,
    /// It will never run: why.
    Refused(String),
}

/// The newest revocation's time that a pinned key signed, in `state`.
fn revoked_at(config: &Config, state: &Path) -> u64 {
    records::<Revocation>(state, "revocations")
        .into_iter()
        .filter(|(_, r)| {
            r.machine == config.machine && r.signed.holds(config, &Revocation::message(&r.machine, r.issued))
        })
        .map(|(_, r)| r.issued)
        .max()
        .unwrap_or(0)
}

/// What becomes of `request` at `now`, from the machine's declaration and its records in
/// `state`: refused when it is for another machine, has ended, lasts longer than
/// [`REQUEST_LIMIT`] or has already run; run when an approval of it, or a live grant that
/// covers its command and asker, was signed by a pinned key after the newest revocation;
/// otherwise it waits.
pub fn decide(config: &Config, state: &Path, request: &Request, now: u64) -> Decision {
    if request.machine != config.machine {
        return Decision::Refused(format!("it is for {}, not {}", request.machine, config.machine));
    }
    if request.command.is_empty() {
        return Decision::Refused("it names no command".into());
    }
    if request.expires.saturating_sub(request.issued) > REQUEST_LIMIT {
        return Decision::Refused(format!("a request lasts at most {REQUEST_LIMIT} seconds"));
    }
    if state.join("runs").join(format!("{}.json", request.id)).exists() {
        return Decision::Refused(format!("{} has already run", request.id));
    }
    if now > request.expires {
        return Decision::Refused(format!("{} ended without an approval", request.id));
    }
    let revoked = revoked_at(config, state);
    let approved = records::<Approval>(state, "approvals")
        .into_iter()
        .any(|(_, approval)| {
            approval.request == *request
                && approval.issued > revoked
                && approval
                    .signed
                    .holds(config, &Approval::message(&approval.request, approval.issued))
        });
    if approved {
        return Decision::Run { by: "approval".into() };
    }
    let granted = records::<Grant>(state, "grants").into_iter().find(|(_, grant)| {
        grant.machine == config.machine
            && grant.issued > revoked
            && now <= grant.expires
            && grant.expires.saturating_sub(grant.issued) <= config.grant_limit
            && grant.holder.as_ref().is_none_or(|holder| *holder == request.asked_by)
            && config
                .scopes
                .get(&grant.scope)
                .is_some_and(|patterns| patterns.iter().any(|p| matches(p, &request.command)))
            && grant.signed.holds(
                config,
                &Grant::message(
                    &grant.machine,
                    &grant.scope,
                    grant.holder.as_deref(),
                    grant.issued,
                    grant.expires,
                ),
            )
    });
    match granted {
        Some((name, _)) => Decision::Run {
            by: format!("grant {name}"),
        },
        None => Decision::Wait,
    }
}

/// The records of one kind in `state`, oldest first, with their names.
fn records<T: for<'de> Deserialize<'de> + Schema>(state: &Path, kind: &str) -> Vec<(String, T)> {
    let mut files: Vec<PathBuf> = fs::read_dir(state.join(kind))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|file| {
            let record = provable_records::decode::<T>(&fs::read(&file).ok()?).ok()?;
            Some((format!("{kind}/{}", file.file_name()?.to_string_lossy()), record))
        })
        .collect()
}

/// Create the record `name` in `state`.
fn create<T: Serialize + Schema>(state: &Path, name: &str, record: &T) -> Result<(), String> {
    let name = Name::new(name).map_err(|e| e.to_string())?;
    provable_records::create(&DirectoryStore::new(state), &name, record)
        .map(drop)
        .map_err(|e| format!("{name}: {e}"))
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn is_id(id: &str) -> bool {
    id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit())
}

/// What one message to the root service asks, and what it answers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asked {
    /// Run this request when something authorizes it.
    Ask(Request),
    /// What became of the request with this id.
    Status(String),
    /// The request with this id.
    Show(String),
    /// The requests waiting for an approval.
    Pending,
    /// The machine's name, its scopes and its grants' limit.
    Declared,
    Approve(Approval),
    Grant(Grant),
    Revoke(Revocation),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Ran(Box<Ran>),
    Running(String),
    Waiting(String),
    Refused(String),
    Request(Box<Request>),
    Pending(Vec<Request>),
    Declared(Config),
    Granted(String),
    Revoked(String),
}

/// The root service's state: the declaration, the records' folder, and the requests whose
/// commands run now.
pub struct Service {
    pub config: Config,
    pub state: PathBuf,
    running: std::sync::Mutex<std::collections::BTreeSet<String>>,
    /// One decision at a time, so a request is never started twice.
    deciding: std::sync::Mutex<()>,
}

impl Service {
    pub fn new(config: Config, state: PathBuf) -> Service {
        Service {
            config,
            state,
            running: Default::default(),
            deciding: Default::default(),
        }
    }

    fn request(&self, id: &str) -> Option<Request> {
        if !is_id(id) {
            return None;
        }
        provable_records::decode(&fs::read(self.state.join("requests").join(format!("{id}.json"))).ok()?).ok()
    }

    fn ran(&self, id: &str) -> Option<Ran> {
        provable_records::decode(&fs::read(self.state.join("runs").join(format!("{id}.json"))).ok()?).ok()
    }

    /// Decide `request` now, and when it is authorized, run it here and answer how it
    /// ended.
    fn settle(&self, request: &Request) -> Answer {
        if let Some(ran) = self.ran(&request.id) {
            return Answer::Ran(Box::new(ran));
        }
        if self.running.lock().expect("running").contains(&request.id) {
            return Answer::Running(request.id.clone());
        }
        let decided = {
            let _one = self.deciding.lock().expect("deciding");
            let decided = decide(&self.config, &self.state, request, now());
            if let Decision::Run { .. } = &decided {
                self.running.lock().expect("running").insert(request.id.clone());
            }
            decided
        };
        match decided {
            Decision::Wait => Answer::Waiting(request.id.clone()),
            Decision::Refused(why) => Answer::Refused(why),
            Decision::Run { by } => {
                let ran = execute(&self.state, request, &by);
                let _ = create(&self.state, &format!("runs/{}.json", request.id), &ran);
                self.running.lock().expect("running").remove(&request.id);
                Answer::Ran(Box::new(ran))
            }
        }
    }

    /// Answer one message.
    pub fn answer(&self, asked: Asked) -> Answer {
        match asked {
            Asked::Ask(request) => {
                if !is_id(&request.id) {
                    return Answer::Refused("a request's id is 32 hex digits".into());
                }
                match self.request(&request.id) {
                    Some(known) if known != request => {
                        return Answer::Refused(format!("{} names another request", request.id));
                    }
                    Some(_) => {}
                    None => {
                        if let Err(why) = create(&self.state, &format!("requests/{}.json", request.id), &request) {
                            return Answer::Refused(why);
                        }
                    }
                }
                self.settle(&request)
            }
            Asked::Status(id) | Asked::Show(id) if self.request(&id).is_none() => {
                Answer::Refused(format!("no request {id} here"))
            }
            Asked::Status(id) => self.settle(&self.request(&id).expect("known")),
            Asked::Show(id) => Answer::Request(Box::new(self.request(&id).expect("known"))),
            Asked::Pending => {
                let now = now();
                Answer::Pending(
                    records::<Request>(&self.state, "requests")
                        .into_iter()
                        .map(|(_, request)| request)
                        .filter(|request| now <= request.expires && self.ran(&request.id).is_none())
                        .filter(|request| decide(&self.config, &self.state, request, now) == Decision::Wait)
                        .collect(),
                )
            }
            Asked::Declared => Answer::Declared(self.config.clone()),
            Asked::Approve(approval) => {
                let message = Approval::message(&approval.request, approval.issued);
                if !approval.signed.holds(&self.config, &message) {
                    return Answer::Refused("the approval is not signed by a key this machine pins".into());
                }
                if self.request(&approval.request.id).as_ref() != Some(&approval.request) {
                    return Answer::Refused(format!("no request {} here as approved", approval.request.id));
                }
                let name = format!("approvals/{}.json", approval.request.id);
                if let Err(why) = create(&self.state, &name, &approval) {
                    return Answer::Refused(why);
                }
                self.settle(&approval.request)
            }
            Asked::Grant(grant) => {
                let message = Grant::message(
                    &grant.machine,
                    &grant.scope,
                    grant.holder.as_deref(),
                    grant.issued,
                    grant.expires,
                );
                if grant.machine != self.config.machine {
                    return Answer::Refused(format!("the grant is for {}", grant.machine));
                }
                if !self.config.scopes.contains_key(&grant.scope) {
                    return Answer::Refused(format!("this machine declares no scope {:?}", grant.scope));
                }
                if grant.expires.saturating_sub(grant.issued) > self.config.grant_limit {
                    return Answer::Refused(format!(
                        "a grant here lasts at most {} seconds",
                        self.config.grant_limit
                    ));
                }
                if !grant.signed.holds(&self.config, &message) {
                    return Answer::Refused("the grant is not signed by a key this machine pins".into());
                }
                let name = format!(
                    "grants/{}-{}.json",
                    grant.issued,
                    crate::roots::digest(&grant.signed.signature)
                );
                match create(&self.state, &name, &grant) {
                    Ok(()) => Answer::Granted(name),
                    Err(why) => Answer::Refused(why),
                }
            }
            Asked::Revoke(revocation) => {
                if revocation.machine != self.config.machine
                    || !revocation.signed.holds(
                        &self.config,
                        &Revocation::message(&revocation.machine, revocation.issued),
                    )
                {
                    return Answer::Refused("the revocation is not signed for this machine by a key it pins".into());
                }
                let name = format!("revocations/{}.json", revocation.issued);
                match create(&self.state, &name, &revocation) {
                    Ok(()) => Answer::Revoked(name),
                    Err(why) => Answer::Refused(why),
                }
            }
        }
    }
}

/// Run `request`'s command, with no shell and nothing on its standard input, its output to
/// `logs/<id>.log` in `state`.
fn execute(state: &Path, request: &Request, by: &str) -> Ran {
    let started = provable_steps::timestamp(SystemTime::now());
    let log = state.join("logs").join(format!("{}.log", request.id));
    let opened = fs::create_dir_all(state.join("logs")).and_then(|()| fs::File::create(&log));
    let (exit_code, error) = match opened.and_then(|out| Ok((out.try_clone()?, out))) {
        Ok((out, err)) => match std::process::Command::new(&request.command[0])
            .args(&request.command[1..])
            .stdin(std::process::Stdio::null())
            .stdout(out)
            .stderr(err)
            .status()
        {
            Ok(status) => (status.code(), None),
            Err(error) => (None, Some(format!("{}: {error}", request.command[0]))),
        },
        Err(error) => (None, Some(format!("{}: {error}", log.display()))),
    };
    let text = fs::read_to_string(&log).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    Ran {
        request: request.clone(),
        authorized_by: by.to_owned(),
        started,
        ended: provable_steps::timestamp(SystemTime::now()),
        exit_code,
        error,
        log: log.display().to_string(),
        tail: lines[lines.len().saturating_sub(20)..]
            .iter()
            .map(|l| (*l).to_owned())
            .collect(),
    }
}

/// Serve `service` on the Unix socket at `socket`, one JSON message to a line from each
/// connection and one answer back, each connection on a thread of its own, until the
/// listener fails.
pub fn serve(service: std::sync::Arc<Service>, socket: &Path) -> Result<(), String> {
    let _ = fs::remove_file(socket);
    let listener = std::os::unix::net::UnixListener::bind(socket).map_err(|e| format!("{}: {e}", socket.display()))?;
    for stream in listener.incoming() {
        let stream = stream.map_err(|e| format!("{}: {e}", socket.display()))?;
        let service = service.clone();
        std::thread::spawn(move || {
            let mut line = String::new();
            let mut reader = BufReader::new(&stream);
            if reader.read_line(&mut line).is_err() {
                return;
            }
            let answer = match serde_json::from_str::<Asked>(&line) {
                Ok(asked) => service.answer(asked),
                Err(error) => Answer::Refused(format!("not a message: {error}")),
            };
            let mut stream = &stream;
            let _ = writeln!(stream, "{}", serde_json::to_string(&answer).expect("JSON"));
        });
    }
    Ok(())
}

/// Ask the root service at `socket`, and read its answer.
pub fn ask(socket: &Path, asked: &Asked) -> Result<Answer, String> {
    let mut stream = std::os::unix::net::UnixStream::connect(socket)
        .map_err(|e| format!("the root service at {}: {e}", socket.display()))?;
    writeln!(stream, "{}", serde_json::to_string(asked).expect("JSON")).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(&stream)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    serde_json::from_str(&line).map_err(|e| format!("the root service's answer: {e}"))
}

/// What a person's key signs, through their machine's hardware: the authority's key, by
/// name, from the machine's routes.
pub fn sign(authority: &str, routes: Option<&str>, message: &[u8], reason: &str) -> Result<Signed, String> {
    let routes = crate::deploy::machine_routes(routes)?;
    let (helper, handle) = match (routes.check(authority), &routes.helper) {
        (Ok(had), Some(helper)) if had.form == provable_trust::Form::Hardware => (
            provable_trust::hardware::Helper {
                program: helper.clone(),
            },
            had.source,
        ),
        (Ok(had), _) => {
            return Err(format!(
                "the authority {authority:?} is {:?} on this machine: only a key the hardware holds approves root",
                had.form
            ));
        }
        (Err(refusal), _) => return Err(format!("the authority that signs: {refusal}")),
    };
    let line = helper.public(&handle)?;
    let mut words = line.split_whitespace();
    let (algorithm, public) = (words.next().unwrap_or_default(), words.next().unwrap_or_default());
    if algorithm != ALGORITHM {
        return Err(format!(
            "the key of {authority:?} is {algorithm:?}: root is approved by an {ALGORITHM} key (provable authority make-key --algorithm {ALGORITHM} --presence)"
        ));
    }
    if !provable_trust::hardware::asks_presence(&handle) {
        return Err(format!(
            "the key of {authority:?} does not ask for its holder's presence: root is approved by a key made with --presence"
        ));
    }
    let signature = helper.sign_bytes_saying(&handle, message, reason)?;
    Ok(Signed {
        algorithm: ALGORITHM.into(),
        public: public.to_owned(),
        signature: provable_trust::hardware::base64(&signature),
    })
}

/// Approve `request` with the authority's key: the prompt names its command and machine.
pub fn approval(request: &Request, authority: &str, routes: Option<&str>) -> Result<Approval, String> {
    let issued = now();
    let reason = format!(
        "run `{}` as root on {} (asked by {})",
        request.said(),
        request.machine,
        request.asked_by
    );
    Ok(Approval {
        request: request.clone(),
        issued,
        signed: sign(authority, routes, &Approval::message(request, issued), &reason)?,
    })
}

/// Grant `scope` of `declared` (its patterns said in the prompt) to `holder`, or to any
/// asker, for `seconds`, with the authority's key.
pub fn grant(
    declared: &Config,
    scope: &str,
    holder: Option<&str>,
    seconds: u64,
    authority: &str,
    routes: Option<&str>,
) -> Result<Grant, String> {
    let patterns = declared
        .scopes
        .get(scope)
        .ok_or_else(|| format!("{} declares no scope {scope:?}", declared.machine))?;
    if seconds == 0 || seconds > declared.grant_limit {
        return Err(format!(
            "a grant on {} lasts 1 to {} seconds",
            declared.machine, declared.grant_limit
        ));
    }
    let issued = now();
    let expires = issued + seconds;
    let reason = format!(
        "let {} run as root on {} for {} hours: {}",
        holder.unwrap_or("anyone who asks"),
        declared.machine,
        seconds.div_ceil(3600),
        patterns.join("; ")
    );
    Ok(Grant {
        machine: declared.machine.clone(),
        scope: scope.to_owned(),
        holder: holder.map(str::to_owned),
        issued,
        expires,
        signed: sign(
            authority,
            routes,
            &Grant::message(&declared.machine, scope, holder, issued, expires),
            &reason,
        )?,
    })
}

/// Revoke every approval and grant signed for `machine` before now.
pub fn revocation(machine: &str, authority: &str, routes: Option<&str>) -> Result<Revocation, String> {
    let issued = now();
    let reason = format!("revoke every root approval and grant on {machine}");
    Ok(Revocation {
        machine: machine.to_owned(),
        issued,
        signed: sign(authority, routes, &Revocation::message(machine, issued), &reason)?,
    })
}

/// The requests that waited on a machine, as this one last saw them
/// (`<cache>/root/pending/<host>.json`), for `provable status` and what shows it: status
/// asks no machine, so whoever asks (`provable root pending HOST`, run at an interval)
/// leaves what it found here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Seen {
    pub host: String,
    /// When it was asked.
    pub at: String,
    pub requests: Vec<Request>,
}

fn seen_file(cache: &Path, host: &str) -> Option<PathBuf> {
    let plain = !host.is_empty()
        && !host.starts_with('.')
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@'));
    plain.then(|| cache.join("root").join("pending").join(format!("{host}.json")))
}

/// Leave what `host` said waits there under `cache`, replacing what was left before:
/// written beside the file and renamed over it, so a reader sees one whole. Whether it
/// differs from what was left: when it is the same requests, nothing is written (`at` is
/// when what waits last changed), so asking at an interval writes only when something
/// changed, and the machine's status is published again only then.
pub fn publish_pending(cache: &Path, host: &str, requests: &[Request]) -> Result<bool, String> {
    let file = seen_file(cache, host).ok_or_else(|| format!("{host:?} cannot name a file"))?;
    let io = |error: std::io::Error| format!("{}: {error}", file.display());
    let before = fs::read(&file)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Seen>(&bytes).ok());
    if before
        .as_ref()
        .map_or(requests.is_empty(), |seen| seen.requests == requests)
    {
        return Ok(false);
    }
    fs::create_dir_all(file.parent().expect("in a folder")).map_err(io)?;
    let seen = Seen {
        host: host.to_owned(),
        at: provable_steps::timestamp(SystemTime::now()),
        requests: requests.to_vec(),
    };
    let beside = file.with_extension(format!("json.{}", std::process::id()));
    fs::write(&beside, serde_json::to_vec_pretty(&seen).expect("plain data")).map_err(io)?;
    fs::rename(&beside, &file).map_err(io)?;
    Ok(true)
}

/// Take the request `id` out of what was left for `host`: it was approved from here.
/// Whether it was there.
pub fn forget_pending(cache: &Path, host: &str, id: &str) -> bool {
    if let Some(mut seen) = seen_file(cache, host)
        .and_then(|file| fs::read(file).ok())
        .and_then(|bytes| serde_json::from_slice::<Seen>(&bytes).ok())
    {
        seen.requests.retain(|request| request.id != id);
        return publish_pending(cache, host, &seen.requests).unwrap_or(false);
    }
    false
}

/// The requests left under `cache` that have not ended at `now` (seconds since 1970), each
/// with the machine it waits on, by machine and then by when it was asked.
pub fn pending_seen(cache: &Path, now: u64) -> Vec<(String, Request)> {
    let mut files: Vec<PathBuf> = fs::read_dir(cache.join("root").join("pending"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "json"))
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|file| serde_json::from_slice::<Seen>(&fs::read(file).ok()?).ok())
        .flat_map(|seen| {
            let host = seen.host;
            let mut requests = seen.requests;
            requests.sort_by_key(|request| request.issued);
            requests.into_iter().map(move |request| (host.clone(), request))
        })
        .filter(|(_, request)| now <= request.expires)
        .collect()
}
