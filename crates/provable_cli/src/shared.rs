//! Passes shared between machines.
//!
//! A pass is made where its check ran, and a gate reads the passes in its own state folder.
//! A target that is checked on more than one machine (a check of each system, each run on a
//! machine of that system) is gated on one of them, which then has to read the passes of the
//! others. So a gate shares what it read: each pass it found in its own folder is kept
//! beside the builds, in the binary cache's folder or object store, signed by a key this
//! machine's hardware holds; and a gate that finds no pass in its own folder takes one from
//! there when a key the target pins (`passKeys`) signed it.
//!
//! The signature is ML-DSA-65, by the same kind of key that co-signs a channel: a shared
//! pass is a new thing, so it starts on an algorithm a quantum computer does not break. It
//! is over [`signed`]: the key and the SHA-256 of the pass record, so a pass cannot be kept
//! under another key than its own. A manifest is shared unsigned: its name is the SHA-256
//! of its bytes, which whoever reads it checks.
//!
//! [`Shared`] is the gate's record store: its own folder first, then what is shared. What
//! a gate learns of a check from another machine's pass it learns through the same code as
//! from its own.

use crate::binary_cache::CacheOverride;
use crate::nix::Nix;
use crate::objects::Objects;
use provable_judgement::{Pass, Recheck, Since, rechecks, since};
use provable_records::project::{self, OfProject};
use provable_records::{Created, Error, Name, Schema, Store, hash};
use provable_trust::Acquired;
use provable_trust::algorithms::{COSIGN, cosign_key, verifies};
use provable_trust::base64::base64;
use provable_trust::hardware::Key;
use serde::{Deserialize, Serialize};
use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// A pass as it is shared: the record a machine made, and that machine's signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedPass {
    /// The key the pass is under.
    pub key: String,
    /// The pass record, byte for byte as the machine that made it keeps it.
    pub record: String,
    /// The signing key's algorithm: `mldsa65`.
    pub algorithm: String,
    /// The public key, in base64, as the key's line has it.
    pub public: String,
    /// The signature over [`signed`], in base64.
    pub signature: String,
}

impl Schema for SharedPass {
    const SCHEMA: &'static str = "provable.shared_pass.v1";
}

/// How the reason ends that a record is not read when the key that signed it is not pinned.
/// It is nobody's word, and a machine whose key is pinned writes its own over it.
pub(crate) const NOT_PINNED: &str = ", which is not among the target's passKeys";

/// What a shared pass's signature is over: the key and the SHA-256 of the pass record, each
/// on a line.
pub fn signed(key: &str, record: &[u8]) -> Vec<u8> {
    format!("provable-pass-v1\n{key}\n{}\n", hash(record)).into_bytes()
}

/// The object a record of this folder is shared as, when it is one that is shared: a pass
/// (`passes/<key>.json`) or a manifest (`manifests/<sha256>.json`).
fn object(name: &Name) -> Option<(String, bool, String)> {
    let text = name.to_string();
    let hash = |rest: &str| {
        rest.strip_suffix(".json")
            .filter(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
            .map(str::to_owned)
    };
    if let Some(key) = text.strip_prefix("passes/").and_then(hash) {
        return Some((format!("provable/passes/{key}.json"), true, key));
    }
    let digest = text.strip_prefix("manifests/").and_then(hash)?;
    Some((format!("provable/manifests/{digest}.json"), false, digest))
}

/// Where passes are shared, and whose are taken.
#[derive(Debug, Clone)]
pub struct Place {
    pub objects: Objects,
    /// The binary cache's URL, as a record names it.
    pub url: String,
    /// The authority the cache is read as, when it asks for one.
    pub reads: Option<Acquired>,
    /// The keys a shared pass must be signed by, one of them: `mldsa65 <base64>` lines.
    pub keys: Vec<String>,
    /// The project that shares there, when its flake declares a name: what an answer and a
    /// taking say they are of. A pass names none, since its key says all that was run.
    pub project: Option<String>,
}

impl Place {
    /// Why what names the project `named` is no word on this one's, or `None` when it is. A
    /// project that declares no name has none to ask for.
    fn of_another(&self, named: Option<&str>) -> Option<String> {
        project::refused(self.project.as_deref()?, named)
    }

    /// The pinned key that is `public`, when one is.
    fn pinned(&self, public: &str) -> bool {
        self.keys.iter().any(|line| cosign_key(line) == Some(public))
    }

    /// The key that signed what is shared as `object`, when it stands and this machine's own
    /// is not to be written there. What a key no longer pinned signed does not: it is
    /// nobody's word, and would keep every other machine's from being read. What is no
    /// record of its kind is left, named by no key, for whoever reads it to say.
    fn stands<T: Schema + serde::de::DeserializeOwned>(
        &self,
        object: &str,
        public: impl Fn(T) -> String,
    ) -> Result<Option<String>, String> {
        let Some(bytes) = self.objects.get(object, self.reads.as_ref())? else {
            return Ok(None);
        };
        Ok(match provable_records::decode(&bytes).map(public) {
            Ok(public) => self.pinned(&public).then_some(public),
            Err(_) => Some(String::new()),
        })
    }

    /// Whether what is at `at` is signed as it says, by a key that is pinned; the error is
    /// why its word is not taken.
    fn vouched(
        &self,
        at: &str,
        (algorithm, public, signature): (&str, &str, &str),
        message: &[u8],
    ) -> Result<(), String> {
        if algorithm != COSIGN || !self.pinned(public) {
            return Err(format!("{at} is signed by {algorithm} {}{NOT_PINNED}", short(public)));
        }
        match verifies(public, message, signature).map_err(|why| format!("{at}: {why}"))? {
            true => Ok(()),
            false => Err(format!(
                "{at}: its signature by {COSIGN} {} does not verify",
                short(public)
            )),
        }
    }

    /// The record `name` as it is shared, checked: a pass by its signature and its key, a
    /// manifest by its name. None when nothing is shared under the name.
    pub(crate) fn take(&self, name: &Name) -> Result<Option<Taken>, String> {
        let Some((object, pass, hash)) = object(name) else {
            return Ok(None);
        };
        let Some(bytes) = self.objects.get(&object, self.reads.as_ref())? else {
            return Ok(None);
        };
        let at = self.objects.named(&object);
        if !pass {
            return if provable_records::hash(&bytes) == hash {
                Ok(Some(Taken {
                    record: bytes,
                    signed: None,
                }))
            } else {
                Err(format!(
                    "{at} is not the manifest its name says: its bytes have another SHA-256"
                ))
            };
        }
        let shared: SharedPass =
            provable_records::decode(&bytes).map_err(|e| format!("{at} is not a shared pass: {e}"))?;
        if shared.key != hash {
            return Err(format!("{at} holds a pass for another key, {}", shared.key));
        }
        self.vouched(
            &at,
            (&shared.algorithm, &shared.public, &shared.signature),
            &signed(&shared.key, shared.record.as_bytes()),
        )?;
        Ok(Some(Taken {
            record: shared.record.clone().into_bytes(),
            signed: Some(shared),
        }))
    }
}

pub use provable_judgement::short;

/// A gate's records: its own folder, then what is shared (see the module).
pub struct Shared<'a> {
    local: &'a dyn Store,
    place: Option<&'a Place>,
    /// Each pass read from this machine's own folder, by its record's name.
    own: RefCell<Vec<Name>>,
    /// Each pass taken from what is shared, by its record's name, as it was signed.
    taken: RefCell<BTreeMap<String, SharedPass>>,
}

/// Where a machine keeps a pass it took from another, as that machine signed it: never among
/// its own (`passes/`), which it shares as its own and reuses.
fn kept(key: &str) -> Result<Name, String> {
    Name::new(format!("shared/passes/{key}.json")).map_err(|e| e.to_string())
}

/// The pass under `key` in the records at `state`: this machine's own, else one an admission
/// here took from another machine and kept. None when neither is there.
pub fn held(state: &std::path::Path, key: &str) -> Result<Option<Pass>, String> {
    let store = provable_records::DirectoryStore::new(state);
    let own = Name::new(format!("passes/{key}.json")).map_err(|e| e.to_string())?;
    if let Some(pass) = provable_records::read::<Pass>(&store, &own).map_err(|e| format!("{own}: {e}"))? {
        return Ok(Some(pass));
    }
    let kept = kept(key)?;
    provable_records::read::<SharedPass>(&store, &kept)
        .map_err(|e| format!("{kept}: {e}"))?
        .map(|shared| provable_records::decode(shared.record.as_bytes()).map_err(|e| format!("{kept}: {e}")))
        .transpose()
}

impl<'a> Shared<'a> {
    pub fn new(local: &'a dyn Store, place: Option<&'a Place>) -> Shared<'a> {
        Shared {
            local,
            place,
            own: Default::default(),
            taken: Default::default(),
        }
    }

    /// The key that signed the pass `name`, when it was taken from what is shared.
    pub fn taken(&self, name: &Name) -> Option<String> {
        self.taken
            .borrow()
            .get(&name.to_string())
            .map(|shared| shared.public.clone())
    }

    /// Keep each pass taken from what is shared, as it was signed (`held`): what an
    /// admission stood on is then read here, whatever becomes of where it is shared.
    pub fn keep(&self) -> Result<(), String> {
        for shared in self.taken.borrow().values() {
            let name = kept(&shared.key)?;
            // One kept already stays: a key has one pass, and the first was as good.
            if self.local.read(&name).map_err(|e| format!("{name}: {e}"))?.is_none() {
                provable_records::create(self.local, &name, shared).map_err(|e| format!("{name}: {e}"))?;
            }
        }
        Ok(())
    }

    /// How many passes were taken from what is shared.
    pub fn takes(&self) -> usize {
        self.taken.borrow().len()
    }

    /// The passes read from this machine's own folder.
    pub fn own(&self) -> Vec<Name> {
        let mut own = self.own.borrow().clone();
        own.sort_by_key(Name::to_string);
        own.dedup();
        own
    }
}

impl Store for Shared<'_> {
    fn create(&self, name: &Name, bytes: &[u8]) -> Result<Created, Error> {
        self.local.create(name, bytes)
    }

    fn read(&self, name: &Name) -> Result<Option<Vec<u8>>, Error> {
        if let Some(bytes) = self.local.read(name)? {
            if name.to_string().starts_with("passes/") {
                self.own.borrow_mut().push(name.clone());
            }
            return Ok(Some(bytes));
        }
        let Some(place) = self.place else {
            return Ok(None);
        };
        match place.take(name) {
            Ok(None) => Ok(None),
            Ok(Some(Taken { record, signed })) => {
                if let Some(shared) = signed {
                    self.taken.borrow_mut().insert(name.to_string(), shared);
                }
                Ok(Some(record))
            }
            // Something shared that cannot be taken is said, never read as nothing shared.
            Err(why) => Err(Error::Io {
                op: "take the shared record",
                path: PathBuf::from(name.to_string()),
                source: std::io::Error::other(why),
            }),
        }
    }

    fn list(&self, prefix: &Name) -> Result<Vec<Name>, Error> {
        self.local.list(prefix)
    }
}

/// What sharing a gate's own passes did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sharing {
    /// Where they are shared.
    pub url: String,
    /// How many passes were signed and written now.
    pub written: usize,
    /// How many were there already.
    pub there: usize,
    /// How many runs of those passes again were signed and written now.
    pub rechecks: usize,
}

/// Share the passes `names` of `local`: each one that does not stand there is signed and
/// written, after the manifest of its outputs, which a gate reads to learn a family's members.
/// `writes` is the authority the cache is written as, when it asks for one.
pub fn share(
    local: &dyn Store,
    place: &Place,
    writes: Option<&Acquired>,
    signer: &Key,
    names: &[Name],
) -> Result<Sharing, String> {
    let mut sharing = Sharing {
        url: place.url.clone(),
        ..Default::default()
    };
    let signing = Signing::of(signer, place);
    for name in names {
        let Some((to, true, key)) = object(name) else {
            continue;
        };
        if place.stands(&to, |shared: SharedPass| shared.public)?.is_some() {
            sharing.there += 1;
            continue;
        }
        let record = local
            .read(name)
            .map_err(|e| format!("{name}: {e}"))?
            .ok_or(format!("{name} is no longer in this machine's records"))?;
        let pass: Pass = provable_records::decode(&record).map_err(|e| format!("{name}: {e}"))?;
        if pass.key.as_str() != key {
            return Err(format!("{name} holds a pass for another key, {}", pass.key));
        }
        if let Some(outputs) = &pass.outputs {
            let manifest = Name::new(outputs.manifest.clone()).map_err(|e| e.to_string())?;
            if let (Some((to, _, _)), Some(bytes)) = (
                object(&manifest),
                local.read(&manifest).map_err(|e| format!("{manifest}: {e}"))?,
            ) {
                place.objects.put(&to, &bytes, writes)?;
            }
        }
        let text = String::from_utf8(record).map_err(|e| format!("{name}: {e}"))?;
        let (public, signature) = signing.sign(&signed(&key, text.as_bytes()))?;
        let shared = SharedPass {
            key,
            record: text,
            algorithm: COSIGN.into(),
            public,
            signature,
        };
        let bytes = provable_records::encode(&shared).map_err(|e| e.to_string())?;
        place.objects.replace(&to, &bytes, writes)?;
        sharing.written += 1;
    }
    Ok(sharing)
}

/// A machine's signing of what it shares: its public key is asked for once, and only when
/// there is something to sign.
struct Signing<'a> {
    signer: &'a Key,
    place: &'a Place,
    public: OnceCell<String>,
}

impl<'a> Signing<'a> {
    fn of(signer: &'a Key, place: &'a Place) -> Signing<'a> {
        Signing {
            signer,
            place,
            public: OnceCell::new(),
        }
    }

    /// The public key, which is one the target pins, and its signature of `message`.
    fn sign(&self, message: &[u8]) -> Result<(String, String), String> {
        let public = match self.public.get() {
            Some(public) => public,
            None => {
                let key = self.key()?;
                self.public.get_or_init(|| key)
            }
        };
        let signature = self.signer.sign(message)?;
        Ok((public.clone(), base64(&signature)))
    }

    /// The public key of the machine, when it is one the target pins.
    fn key(&self) -> Result<String, String> {
        let key = self.signer.public_of(COSIGN)?;
        if !self.place.pinned(&key) {
            return Err(format!(
                "this machine's key ({COSIGN} {}) is not among the target's passKeys, so no gate would take its word",
                short(&key)
            ));
        }
        Ok(key)
    }
}

/// One run of a pass again, as it is shared (`provable/rechecks/<key>/<run>.json` beside
/// the passes): the record the machine that ran it keeps, and that machine's signature.
/// What a machine has seen of a pass since it was made is evidence as the pass is, and a
/// reader on another machine counts it only when a pinned key signed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedRecheck {
    /// The key of the pass that ran again, and the run that ran it.
    pub key: String,
    pub run: String,
    /// The recheck record, byte for byte as the machine that made it keeps it.
    pub record: String,
    pub algorithm: String,
    pub public: String,
    /// The signature over [`signed_recheck`], in base64.
    pub signature: String,
}

impl Schema for SharedRecheck {
    const SCHEMA: &'static str = "provable.shared_recheck.v1";
}

/// What a shared recheck's signature is over: the pass's key, the run, and the SHA-256 of
/// the record, each on a line.
pub fn signed_recheck(key: &str, run: &str, record: &[u8]) -> Vec<u8> {
    format!("provable-recheck-v1\n{key}\n{run}\n{}\n", hash(record)).into_bytes()
}

/// What this machine has shared already, so that a gate asks the cache only about what is
/// new: `shared/rechecks/<signer>/<key>/<run>.json` in its own folder, written once the
/// object is there. `<signer>` begins the SHA-256 of the public key that signed it: it
/// stands while that key is pinned.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SharedMark {
    /// Where it was shared.
    url: String,
}

impl Schema for SharedMark {
    const SCHEMA: &'static str = "provable.shared_mark.v1";
}

/// The mark that the run `run` of the pass under `key` again is shared, signed by `public`.
fn mark(public: &str, key: &str, run: &str) -> Result<Name, String> {
    let signer = &hash(public.as_bytes())[..16];
    Name::new(format!("shared/rechecks/{signer}/{key}/{run}.json")).map_err(|e| e.to_string())
}

/// Share what this machine saw of the passes `passes` when it ran them again: each run of
/// one that it has not shared is signed and written beside the passes; how many were.
pub fn share_rechecks(
    local: &dyn Store,
    place: &Place,
    writes: Option<&Acquired>,
    signer: &Key,
    passes: &[Name],
) -> Result<usize, String> {
    let signing = Signing::of(signer, place);
    let pinned: Vec<&str> = place.keys.iter().filter_map(|line| cosign_key(line)).collect();
    let mut written = 0;
    for pass in passes {
        let Some((_, true, key)) = object(pass) else { continue };
        for (name, recheck) in rechecks(local, &key) {
            let mut marked = false;
            for public in &pinned {
                let mark = mark(public, &key, &recheck.run)?;
                marked = marked || local.read(&mark).map_err(|e| format!("{mark}: {e}"))?.is_some();
            }
            if marked {
                continue;
            }
            let record = local
                .read(&name)
                .map_err(|e| format!("{name}: {e}"))?
                .ok_or(format!("{name} is no longer in this machine's records"))?;
            let to = format!("provable/rechecks/{key}/{}.json", recheck.run);
            let by = match place.stands(&to, |shared: SharedRecheck| shared.public)? {
                Some(by) => by,
                None => {
                    let text = String::from_utf8(record).map_err(|e| format!("{name}: {e}"))?;
                    let (public, signature) = signing.sign(&signed_recheck(&key, &recheck.run, text.as_bytes()))?;
                    let shared = SharedRecheck {
                        key: key.clone(),
                        run: recheck.run.clone(),
                        record: text,
                        algorithm: COSIGN.into(),
                        public: public.clone(),
                        signature,
                    };
                    let bytes = provable_records::encode(&shared).map_err(|e| e.to_string())?;
                    place.objects.replace(&to, &bytes, writes)?;
                    written += 1;
                    public
                }
            };
            let mark = mark(&by, &key, &recheck.run)?;
            provable_records::create(local, &mark, &SharedMark { url: place.url.clone() })
                .map_err(|e| format!("{mark}: {e}"))?;
        }
    }
    Ok(written)
}

impl Place {
    /// Each run of the pass under `key` again that a pinned key signed, checked: for that
    /// key and run. One that cannot be read, or whose signature is not that key's, is said
    /// and never passed over: what it says might be that the pass failed. One another key
    /// signed is nobody's word, that it failed or that it did not: the machine that ran it
    /// shares it again under its new key, for as long as it has the record.
    fn observed(&self, key: &str) -> Result<Vec<Recheck>, String> {
        let mut seen = vec![];
        for name in self
            .objects
            .list(&format!("provable/rechecks/{key}"), self.reads.as_ref())?
        {
            let Some(bytes) = self.objects.get(&name, self.reads.as_ref())? else {
                continue;
            };
            let at = self.objects.named(&name);
            let shared: SharedRecheck =
                provable_records::decode(&bytes).map_err(|e| format!("{at} is not a shared recheck: {e}"))?;
            if !self.pinned(&shared.public) {
                continue;
            }
            self.vouched(
                &at,
                (&shared.algorithm, &shared.public, &shared.signature),
                &signed_recheck(&shared.key, &shared.run, shared.record.as_bytes()),
            )?;
            let recheck: Recheck = provable_records::decode(shared.record.as_bytes())
                .map_err(|e| format!("{at} holds no recheck: {e}"))?;
            if shared.key != key || recheck.key != key || recheck.run != shared.run {
                return Err(format!("{at} holds a recheck of another pass or run"));
            }
            seen.push(recheck);
        }
        Ok(seen)
    }
}

/// Every run of a check again under a key: this machine's and those other machines shared.
pub struct Runs {
    /// Each once, by its run, so in the order they began: a run's id begins with its time.
    pub runs: BTreeMap<String, Recheck>,
    /// The runs among them that this machine made.
    pub here: BTreeSet<String>,
    /// Why those of other machines could not be read, when they could not.
    pub unseen: Option<String>,
}

impl Runs {
    /// The runs of `key` recorded in `store`, and those shared in `place`, when one is given.
    /// A pass made elsewhere is run again elsewhere, so this machine's own say nothing of it.
    pub fn of(store: &dyn Store, key: &str, place: Option<&Place>) -> Runs {
        let own = rechecks(store, key).into_iter().map(|(_, recheck)| recheck);
        let mut runs: BTreeMap<String, Recheck> = own.map(|recheck| (recheck.run.clone(), recheck)).collect();
        let here = runs.keys().cloned().collect();
        let mut unseen = None;
        match place.map(|place| place.observed(key)) {
            Some(Ok(shared)) => {
                for recheck in shared {
                    runs.entry(recheck.run.clone()).or_insert(recheck);
                }
            }
            Some(Err(why)) => unseen = Some(why),
            None => {}
        }
        Runs { runs, here, unseen }
    }

    /// What they come to.
    pub fn since(&self) -> Since {
        since(self.runs.values().map(|recheck| (recheck.run.clone(), recheck.agreed)))
    }
}

/// A record taken from what is shared: its bytes, and for a pass the signed record that held
/// it.
pub(crate) struct Taken {
    pub record: Vec<u8>,
    pub signed: Option<SharedPass>,
}

/// What a machine that makes its system's part of a commit says became of it, for the gate
/// elsewhere that waits on that part: `provable/answers/<target>/<commit>/<system>.json`
/// beside the passes, signed as a shared pass is. With nothing unmet, its passes and builds
/// are there to be taken. With something unmet, waiting longer gets nothing: the gate that
/// asked stops, and says what this says. An answer with nothing unmet stands. One that
/// refuses may be asked again (`gate`), and the next answer is `<system>.2.json`, then
/// `<system>.3.json`: each refusal stays where it was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The project whose commit it is, when its flake declares a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub target: String,
    pub commit: String,
    pub system: String,
    pub at: String,
    /// Each thing the target requires of this system that the commit does not meet here.
    pub unmet: Vec<Unmet>,
    pub algorithm: String,
    pub public: String,
    /// Over [`Answer::signed`], in base64.
    pub signature: String,
}

/// One requirement an [`Answer`] says is not met, and why, as the gate there said it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unmet {
    pub kind: String,
    pub name: String,
    pub why: String,
    /// The same in one word, as the gate there recorded it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<provable_judgement::Reason>,
}

impl Schema for Answer {
    const SCHEMA: &'static str = "provable.answer.v3";
    /// v2 gives no `reason` for what is unmet, and v1 does not name the project either.
    const BEFORE: &'static [&'static str] = &["provable.answer.v2", Self::UNNAMED];
}

impl OfProject for Answer {
    const UNNAMED: &'static str = "provable.answer.v1";
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

/// The first line or two of what is signed of a machine's part of a commit: what kind of
/// statement it is, and the project, when it names one.
fn heads(kind: &str, project: Option<&str>) -> String {
    match project {
        Some(project) => format!("provable-{kind}-v2\n{project}"),
        None => format!("provable-{kind}-v1"),
    }
}

/// The file of a system's `nth` answer or taking for a commit, counted from one.
fn nth_file(system: &str, nth: usize) -> String {
    match nth {
        0 | 1 => format!("{system}.json"),
        _ => format!("{system}.{nth}.json"),
    }
}

impl Answer {
    /// What the signature is over: what the answer is of and when, and the SHA-256 of what
    /// it says is unmet.
    pub fn signed(&self) -> Vec<u8> {
        let unmet = serde_json::to_vec(&self.unmet).expect("plain data");
        format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n",
            heads("answer", self.project()),
            self.target,
            self.commit,
            self.system,
            self.at,
            hash(&unmet)
        )
        .into_bytes()
    }

    /// What it says of the requirement `name`, when it says that is not met.
    pub fn unmet_of(&self, kind: &str, name: &str) -> Option<&Unmet> {
        self.unmet.iter().find(|unmet| unmet.kind == kind && unmet.name == name)
    }

    /// Itself, as a request made after it names it.
    pub fn refused(&self) -> String {
        format!("{} refused it at {}", self.system, self.at)
    }

    /// One line of what is unmet, for a person.
    pub fn said(&self) -> String {
        self.unmet
            .iter()
            .map(|unmet| format!("{} {}: {}", unmet.kind, unmet.name, unmet.why))
            .collect::<Vec<_>>()
            .join("; ")
    }
}

impl Place {
    /// Every answer the machine of `system` gave for `commit`, the first first.
    pub fn answers(&self, target: &str, commit: &str, system: &str) -> Result<Vec<Answer>, String> {
        let mut answers = vec![];
        while let Some(answer) = self.answered(target, commit, system, answers.len() + 1)? {
            answers.push(answer);
        }
        Ok(answers)
    }

    /// The `nth` answer of the machine of `system` for `commit`, when it has given it,
    /// checked as a shared pass is: signed by a key the target pins.
    pub fn answered(&self, target: &str, commit: &str, system: &str, nth: usize) -> Result<Option<Answer>, String> {
        self.told(target, commit, system, nth)
    }

    /// The `nth` statement of its kind by the machine of `system` about its part of
    /// `commit`, when it has made it, checked as a shared pass is.
    fn told<T: OfPart>(&self, target: &str, commit: &str, system: &str, nth: usize) -> Result<Option<T>, String> {
        let object = T::object(target, commit, system, nth);
        let Some(bytes) = self.objects.get(&object, self.reads.as_ref())? else {
            return Ok(None);
        };
        let at = self.objects.named(&object);
        let told: T = provable_records::decode(&bytes).map_err(|e| format!("{at} is not {}: {e}", T::WHAT))?;
        if told.part() != (target, commit, system) {
            return Err(format!("{at} is of another target, commit or system"));
        }
        if let Some(why) = self.of_another(told.project()) {
            return Err(format!("{at} {why}"));
        }
        self.vouched(&at, told.signature(), &told.signed())?;
        Ok(Some(told))
    }
}

/// What a machine says of its system's part of a commit, signed, in a folder of its own
/// beside the passes.
trait OfPart: OfProject + serde::de::DeserializeOwned {
    /// Its folder under `provable/`.
    const FOLDER: &'static str;
    /// What one is called where a file is not one.
    const WHAT: &'static str;

    /// The target, the commit and the system.
    fn part(&self) -> (&str, &str, &str);
    /// The algorithm, the public key and the signature.
    fn signature(&self) -> (&str, &str, &str);
    /// What the signature is over.
    fn signed(&self) -> Vec<u8>;
    /// This, with its signature.
    fn sealed(self, public: String, signature: String) -> Self;

    fn object(target: &str, commit: &str, system: &str, nth: usize) -> String {
        format!("provable/{}/{target}/{commit}/{}", Self::FOLDER, nth_file(system, nth))
    }
}

macro_rules! of_part {
    ($record:ty, $folder:literal, $what:literal) => {
        impl OfPart for $record {
            const FOLDER: &'static str = $folder;
            const WHAT: &'static str = $what;
            fn part(&self) -> (&str, &str, &str) {
                (&self.target, &self.commit, &self.system)
            }
            fn signature(&self) -> (&str, &str, &str) {
                (&self.algorithm, &self.public, &self.signature)
            }
            fn signed(&self) -> Vec<u8> {
                <$record>::signed(self)
            }
            fn sealed(self, public: String, signature: String) -> Self {
                Self {
                    algorithm: COSIGN.into(),
                    public,
                    signature,
                    ..self
                }
            }
        }
    };
}
of_part!(Answer, "answers", "an answer");
of_part!(Working, "working", "a note that a request was taken");
of_part!(Waiting, "waiting", "a note that a request waits");

/// Sign `told` and keep it as the `nth` of its kind, unless one is there. Whether it was
/// written.
fn tell<T: OfPart>(
    place: &Place,
    writes: Option<&Acquired>,
    signer: &Key,
    nth: usize,
    told: T,
) -> Result<bool, String> {
    let (target, commit, system) = told.part();
    let object = T::object(target, commit, system, nth);
    if place.objects.get(&object, place.reads.as_ref())?.is_some() {
        return Ok(false);
    }
    let (public, signature) = Signing::of(signer, place).sign(&told.signed())?;
    let bytes = project::encode(&told.sealed(public, signature))?;
    place.objects.put(&object, &bytes, writes)
}

/// That a machine has taken a request for its system's part of a commit and is working on
/// it: `provable/working/<target>/<commit>/<system>.json`, beside the answer it will give,
/// signed the same way. A gate that waits on that part reads it, so a request nobody took
/// (no machine builds for the repository, or none was reached) is told from one a machine
/// is still working on, where both were only "no answer yet".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Working {
    /// The project whose commit it is, when its flake declares a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub target: String,
    pub commit: String,
    pub system: String,
    /// When it took the request.
    pub at: String,
    pub algorithm: String,
    pub public: String,
    /// Over [`Working::signed`], in base64.
    pub signature: String,
}

impl Schema for Working {
    const SCHEMA: &'static str = "provable.working.v2";
    const BEFORE: &'static [&'static str] = &[Self::UNNAMED];
}

impl OfProject for Working {
    const UNNAMED: &'static str = "provable.working.v1";
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

impl Working {
    /// What the signature is over: what was taken, by which system, and when.
    pub fn signed(&self) -> Vec<u8> {
        format!(
            "{}\n{}\n{}\n{}\n{}\n",
            heads("working", self.project()),
            self.target,
            self.commit,
            self.system,
            self.at
        )
        .into_bytes()
    }
}

impl Place {
    /// When a machine of `system` took the request for `commit`, when one has said so,
    /// checked as its answer is: signed by a key the target pins. The `nth` taking is the
    /// one its `nth` answer follows.
    pub fn working(&self, target: &str, commit: &str, system: &str, nth: usize) -> Result<Option<Working>, String> {
        self.told(target, commit, system, nth)
    }

    /// Since when a machine of `system` has the request for `commit` and could not start on
    /// it, when one has said so. The `nth` such note is of the `nth` taking.
    pub fn waiting(&self, target: &str, commit: &str, system: &str, nth: usize) -> Result<Option<Waiting>, String> {
        self.told(target, commit, system, nth)
    }
}

/// That a machine has a request for its system's part of a commit and has not started on it,
/// since it is not its turn: `provable/waiting/<target>/<commit>/<system>.json`, signed as
/// the note that follows it is ([`Working`]). A machine that is busy is so told from one
/// that is away. It says how things were when it was written, once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// The project whose commit it is, when its flake declares a name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub target: String,
    pub commit: String,
    pub system: String,
    /// When it had the request and could not start.
    pub at: String,
    /// What for: counts of what is before it, and no other project's name.
    pub on: String,
    pub algorithm: String,
    pub public: String,
    /// Over [`Waiting::signed`], in base64.
    pub signature: String,
}

impl Schema for Waiting {
    const SCHEMA: &'static str = "provable.waiting.v1";
}

impl OfProject for Waiting {
    // Its first version may name a project already.
    const UNNAMED: &'static str = Self::SCHEMA;
    fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }
}

impl Waiting {
    /// What the signature is over: what waits, on which system, since when and for what.
    pub fn signed(&self) -> Vec<u8> {
        format!(
            "{}\n{}\n{}\n{}\n{}\n{}\n",
            heads("waiting", self.project()),
            self.target,
            self.commit,
            self.system,
            self.at,
            hash(self.on.as_bytes())
        )
        .into_bytes()
    }
}

/// Say that this machine has the request for its part of `commit` and waits for its turn:
/// sign and keep the note, unless one is there that no answer has followed. Whether it was
/// written.
pub fn waiting(
    place: &Place,
    writes: Option<&Acquired>,
    signer: &Key,
    (target, commit, system): (&str, &str, &str),
    at: String,
    on: String,
) -> Result<bool, String> {
    let nth = place.answers(target, commit, system)?.len() + 1;
    let waiting = Waiting {
        project: place.project.clone(),
        target: target.into(),
        commit: commit.into(),
        system: system.into(),
        at,
        on,
        algorithm: String::new(),
        public: String::new(),
        signature: String::new(),
    };
    tell(place, writes, signer, nth, waiting)
}

/// Say that this machine has taken the request for its part of `commit`: sign and keep the
/// note, unless one is there that no answer has followed. Whether it was written.
pub fn working(
    place: &Place,
    writes: Option<&Acquired>,
    signer: &Key,
    (target, commit, system): (&str, &str, &str),
    at: String,
) -> Result<bool, String> {
    let nth = place.answers(target, commit, system)?.len() + 1;
    let working = Working {
        project: place.project.clone(),
        target: target.into(),
        commit: commit.into(),
        system: system.into(),
        at,
        algorithm: String::new(),
        public: String::new(),
        signature: String::new(),
    };
    tell(place, writes, signer, nth, working)
}

/// Say what became of this machine's part of `commit`: sign and keep the answer, after any
/// that refused, unless one is there with nothing unmet. Whether it was written.
pub fn answer(
    place: &Place,
    writes: Option<&Acquired>,
    signer: &Key,
    (target, commit, system): (&str, &str, &str),
    at: String,
    unmet: Vec<Unmet>,
) -> Result<bool, String> {
    let before = place.answers(target, commit, system)?;
    if before.last().is_some_and(|answer| answer.unmet.is_empty()) {
        return Ok(false);
    }
    let answer = Answer {
        project: place.project.clone(),
        target: target.into(),
        commit: commit.into(),
        system: system.into(),
        at,
        unmet,
        algorithm: String::new(),
        public: String::new(),
        signature: String::new(),
    };
    tell(place, writes, signer, before.len() + 1, answer)
}

/// Where passes are shared and what writes there, or why that place could not be reached.
pub(crate) type Reached = Result<(Place, Result<Option<provable_trust::Acquired>, String>), String>;

/// Where `target`'s passes are shared, as this machine has it, and how it writes there.
pub(crate) fn place_of(
    nix: &dyn Nix,
    cache: &CacheOverride,
    at: &str,
    target: &provable_judgement::declared::Target,
) -> Reached {
    let builds = nix.builds(at, &nix.system()?).ok();
    place_in(cache, builds.and_then(|builds| builds.binary_cache), target)
}

/// The same, where the binary cache the flake declares is known.
pub(crate) fn place_in(
    cache: &CacheOverride,
    declared: Option<provable_judgement::declared::DeclaredCache>,
    target: &provable_judgement::declared::Target,
) -> Reached {
    let applied = cache.apply(declared)?;
    let place = Place {
        objects: crate::objects::Objects::of(&applied.cache.url)?,
        url: applied.cache.url.clone(),
        reads: applied.cache.reads.clone(),
        keys: target.pass_keys.clone(),
        project: target.project.clone(),
    };
    Ok((place, applied.cache.writes))
}
