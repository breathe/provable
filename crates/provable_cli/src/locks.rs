//! What provable's runs on one machine wait for each other over: a checkout, the machine, the
//! Nix store, a check's key, and the locks checks name. Each is a locked file under the cache
//! folder, freed however its holder ends, that says who holds it for those who wait.

use provable_effect::service::Holder;
use provable_records::digest;
use provable_steps::held::{Held, lock_file, say, since_left, taken};
use std::fs;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// How long between looks at a lock another holds. One is asked for again and not waited for:
/// a wait can then be interrupted, and of several that wait to share a lock, macOS wakes one
/// when it is free, and the next only when that one lets it go.
pub(crate) const LOOK: Duration = Duration::from_millis(50);

fn interrupted_by(flag: Option<&AtomicBool>) -> bool {
    flag.is_some_and(|flag| flag.load(Ordering::SeqCst))
}

/// The lock of the checkout `flake`, taken for `run`: `<cache>/locks/run-<flake digest>`,
/// held until the file is dropped. When another run holds it, says so and waits, and gives
/// the seconds waited. The file names its holder (`<run> <pid>`).
pub fn run_lock(cache: &Path, flake: &Path, run: &str) -> io::Result<(fs::File, Option<f64>)> {
    let folder = cache.join("locks");
    fs::create_dir_all(&folder)?;
    let path = folder.join(format!("run-{}", digest(&flake.display().to_string())));
    let mut lock = lock_file(&path)?;
    let mut waited = None;
    if !taken(lock.try_lock())? {
        let holder = fs::read_to_string(&path).unwrap_or_default();
        eprintln!(
            "provable prove: waiting for run {} in this checkout, which holds its checks' outputs",
            holder.trim()
        );
        let started = Instant::now();
        lock.lock()?;
        waited = Some(started.elapsed().as_secs_f64());
    }
    say(&mut lock, format!("{run} {}\n", std::process::id()))?;
    Ok((lock, waited))
}

/// The machine held while a step's command runs: shared by every step, so that an exclusive one
/// can hold it alone (`exclusive = true`). Held until dropped; its note goes with it. The
/// command is given what holds it ([`Machine::lent`]), so were this process killed, the
/// machine is held until the command has ended.
#[derive(Debug)]
pub struct Machine {
    pub exclusive: bool,
    /// How long the step waited for it, when it did.
    pub waited: Option<f64>,
    /// The steps it waited for, as each wrote itself: its run, check and checkout.
    pub waited_for: Vec<String>,
    /// Dropped first: the note goes before what it says is held.
    note: Note,
    lock: Held,
    /// An exclusive step holds the gate too, so that no step starts while it waits or runs.
    gate: Option<Held>,
}

impl Machine {
    /// What the step's command is given, so that the machine is held while any of it runs.
    pub fn lent(&self) -> io::Result<Vec<OwnedFd>> {
        let held = [Some(&self.lock), self.gate.as_ref(), self.note.alive.as_ref()];
        held.into_iter().flatten().map(Held::lent).collect()
    }

    /// Leave the machine to the step's command, some of which still runs.
    pub fn leave(mut self) {
        if let Some(alive) = self.note.alive.take() {
            alive.leave();
        }
        self.lock.leave();
        if let Some(gate) = self.gate {
            gate.leave();
        }
    }
}

/// A note a holder writes of itself, for whoever waits to say, removed when it is dropped.
/// The holder keeps the note's file locked for as long as it lives, so a note one that was
/// killed left behind is known for what it is: nobody's ([`notes_in`]). One left to a step's
/// command stays, and is the command's.
#[derive(Debug)]
struct Note {
    path: PathBuf,
    alive: Option<Held>,
}

impl Note {
    /// `holder`'s note in `folder`, which is made. It is there under its name only once it is
    /// locked and written, so that no reader takes it for a dead one's.
    fn write(folder: &Path, holder: &str) -> io::Result<Note> {
        use std::io::Write;
        static NOTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        fs::create_dir_all(folder)?;
        let name = format!(
            "{}-{}",
            std::process::id(),
            NOTES.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        );
        let (made, path) = (folder.join(format!(".{name}")), folder.join(name));
        let mut alive = fs::File::create(&made)?;
        alive.lock()?;
        writeln!(alive, "{holder}")?;
        fs::rename(&made, &path)?;
        Ok(Note {
            path,
            alive: Some(Held::new(alive)),
        })
    }
}

impl Drop for Note {
    fn drop(&mut self) {
        if self.alive.is_some() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// The notes in `folder` of the holders that live, each as its holder wrote itself, sorted.
/// One whose holder is gone says nothing of now: it is removed, and not given. One that a
/// killed provable left to what it started says so.
pub fn notes_in(folder: &Path) -> Vec<String> {
    let live = |path: PathBuf| -> Option<String> {
        if path.file_name()?.to_str()?.starts_with('.') {
            return None;
        }
        let file = fs::File::open(&path).ok()?;
        match file.try_lock_shared() {
            Ok(()) => {
                let _ = fs::remove_file(&path);
                None
            }
            Err(_) => {
                let said = fs::read_to_string(&path).ok()?;
                // `<process>-<count>`, as `Note::write` names it.
                let process = path.file_name()?.to_str()?.split('-').next()?.parse();
                let left = process.map_or("", since_left);
                Some(format!("{}{left}", said.trim()))
            }
        }
    };
    let mut notes: Vec<String> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(|entry| live(entry.ok()?.path()))
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect();
    notes.sort();
    notes
}

/// The folder a holder is of, as its note names it: whole, since who reads it is elsewhere.
pub fn named(folder: &Path) -> String {
    folder
        .canonicalize()
        .unwrap_or_else(|_| folder.to_path_buf())
        .display()
        .to_string()
}

/// Hold the machine (`<cache>/machine/machine`) for a step: shared, or alone when `exclusive`.
///
/// A step that holds it shared runs beside any other; an exclusive one waits until none holds it,
/// and then none starts until it ends. The gate (`<cache>/machine/gate`) comes first: a
/// shared step passes through it, and an exclusive one holds it while it waits, so that steps
/// starting one after another cannot keep an exclusive one waiting for ever. Each holder writes a
/// note of itself (`<cache>/machine/held/`), removed when it lets go, so that an exclusive step
/// can say what it waited for. Only provable's steps take it: what else runs on the machine, it does not
/// hold back.
///
/// So an exclusive step that waits is certain of its turn, and for as long as it waits nothing
/// else starts: that is what exclusive means, and what it costs. An exclusive check is for when
/// someone asks for its answer (`on.named`), not for a schedule that runs it beside
/// whatever the machine is doing.
pub fn machine(
    cache: &Path,
    exclusive: bool,
    holder: &str,
    interrupted: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Machine, ExclusiveError> {
    let io = |error| ExclusiveError::Io("machine".into(), error);
    let folder = cache.join("machine");
    let notes = folder.join("held");
    fs::create_dir_all(&notes).map_err(io)?;
    let open = |name: &str| lock_file(&folder.join(name)).map_err(io);
    // Not `lock`: a folder of the cache with a file of that name is a slot (`cache::held`).
    let (gate, lock) = (open("gate")?, open("machine")?);
    let started = Instant::now();
    let mut waited_for: Option<Vec<String>> = None;
    let waiting = folder.join("waiting");
    let mut wait = |what: &str| -> Result<(), ExclusiveError> {
        if waited_for.is_none() {
            waited_for = Some(said_wait(&folder, what, what == "an exclusive check"));
        }
        if interrupted_by(interrupted) {
            return Err(ExclusiveError::Interrupted("machine".into()));
        }
        std::thread::sleep(LOOK);
        Ok(())
    };
    // An exclusive step takes each lock alone, and any other shares it.
    let take = |lock: &fs::File| {
        taken(if exclusive {
            lock.try_lock()
        } else {
            lock.try_lock_shared()
        })
        .map_err(io)
    };
    // Through the gate: held, by an exclusive step, for as long as it waits and runs.
    // A step that is not exclusive passes through it shared, so two of them starting at the
    // same moment do not find each other in it: only an exclusive step holds one back, and
    // only then does a step say it waited for one. An exclusive step takes it alone, and
    // may find a step passing through, which is gone in a moment and is not waited for by
    // name.
    let mut passing = 0;
    while !take(&gate)? {
        if exclusive && passing < 40 {
            passing += 1;
            std::thread::sleep(Duration::from_millis(5));
        } else {
            wait("an exclusive check")?;
        }
    }
    // An exclusive step that holds the gate says so while it waits for the machine, so that a
    // step held at the gate can name it; the note goes when it holds the machine or gives up.
    let waiting_note = exclusive.then(|| Note::write(&waiting, holder).ok()).flatten();
    let what = if exclusive {
        "the machine alone"
    } else {
        "an exclusive check"
    };
    while !take(&lock)? {
        wait(what)?;
    }
    drop(waiting_note);
    let gate = if exclusive {
        Some(gate)
    } else {
        let _ = gate.unlock();
        None
    };
    Ok(Machine {
        note: Note::write(&notes, holder).map_err(io)?,
        exclusive,
        waited: waited_for.is_some().then(|| started.elapsed().as_secs_f64()),
        waited_for: waited_for.unwrap_or_default(),
        lock: Held::new(lock),
        gate: gate.map(Held::new),
    })
}

/// The store held by a run of provable's (shared), or by a collection (alone): between a
/// path Nix makes and the root provable gives it, only this keeps a collection from
/// deleting it. Held until dropped; its note goes with it.
#[derive(Debug)]
pub struct Store {
    /// How long it was waited for, in seconds, when a collection held it.
    pub waited: Option<f64>,
    /// Dropped first: the note goes before what it says is held.
    _note: Note,
    _lock: fs::File,
}

/// The folder of the store's lock (`<cache>/machine/store`) and its holders' notes.
fn store_folder(cache: &Path) -> PathBuf {
    cache.join("machine").join("store")
}

/// Open the store's lock under `cache`, ready to take.
fn store_lock(cache: &Path) -> io::Result<fs::File> {
    let folder = store_folder(cache);
    fs::create_dir_all(folder.join("held"))?;
    lock_file(&folder.join("lock"))
}

/// Write `holder`'s note beside the store's lock, for whoever waits to say.
fn store_note(cache: &Path, holder: &str) -> io::Result<Note> {
    let since = provable_steps::timestamp(SystemTime::now());
    Note::write(&store_folder(cache).join("held"), &format!("{holder}, since {since}"))
}

/// Who holds the store under `cache` now, each as it wrote itself, and since when.
pub fn store_held(cache: &Path) -> Vec<String> {
    notes_in(&store_folder(cache).join("held"))
}

/// Hold the store under `cache` for a run of provable's, shared with every other run. Only
/// a collection holds it alone; while one runs, this waits for it, and says so.
pub fn store(cache: &Path, holder: &str) -> io::Result<Store> {
    let lock = store_lock(cache)?;
    let mut waited = None;
    if !taken(lock.try_lock_shared())? {
        let by = match store_held(cache) {
            held if held.is_empty() => "it has not said which it is".to_owned(),
            held => held.join("; "),
        };
        eprintln!("provable: waiting for the store's garbage collection to end ({by})");
        let since = Instant::now();
        while !taken(lock.try_lock_shared())? {
            std::thread::sleep(LOOK);
        }
        let seconds = since.elapsed().as_secs_f64();
        eprintln!("provable: the garbage collection ended; waited {seconds:.0}s for it");
        waited = Some(seconds);
    }
    Ok(Store {
        waited,
        _note: store_note(cache, holder)?,
        _lock: lock,
    })
}

/// Hold the store under `cache` alone, for a collection, when no run of provable's holds
/// it; when one does, it is not waited for, and those that hold it are given instead. A
/// collection waits for nobody, so nobody waits behind one that waits.
pub fn collecting(cache: &Path, holder: &str) -> io::Result<Result<Store, Vec<String>>> {
    let lock = store_lock(cache)?;
    if !taken(lock.try_lock())? {
        return Ok(Err(store_held(cache)));
    }
    Ok(Ok(Store {
        waited: None,
        _note: store_note(cache, holder)?,
        _lock: lock,
    }))
}

/// The turn to run what a key names: one step at a time runs the command a key is of, among
/// the machine's runs in whichever checkout, so a second that needs the same pass finds the
/// one the first made (docs/design.md, A run's subject). Held until dropped, and its file
/// removed then; one a killed process left is taken by whoever comes next.
#[derive(Debug)]
pub struct KeyTurn {
    /// How long the step waited for it, when another held it.
    pub waited: Option<f64>,
    /// Who held it then, as the holder wrote it.
    pub holder: Option<Holder>,
    path: PathBuf,
    _lock: fs::File,
}

impl Drop for KeyTurn {
    fn drop(&mut self) {
        // While it is still held, so that it is this turn's file and no later one's.
        let _ = fs::remove_file(&self.path);
    }
}

/// Take the turn of `key` on the machine (`<cache>/turns/<key>`), for `purpose`. One
/// another step holds is waited for: `waiting` is told, once, who holds it; `interrupted`
/// ends the wait, which gives none.
pub fn key_turn(
    cache: &Path,
    key: &str,
    purpose: &str,
    waiting: &mut dyn FnMut(Option<&Holder>),
    interrupted: &AtomicBool,
) -> io::Result<Option<KeyTurn>> {
    use std::os::unix::fs::MetadataExt;
    let folder = cache.join("turns");
    fs::create_dir_all(&folder)?;
    let path = folder.join(key);
    let started = Instant::now();
    let mut waited_for: Option<Option<Holder>> = None;
    loop {
        let mut lock = lock_file(&path)?;
        if !taken(lock.try_lock())? {
            if waited_for.is_none() {
                let holder = provable_records::files::json(&path);
                waiting(holder.as_ref());
                waited_for = Some(holder);
            }
            if interrupted_by(Some(interrupted)) {
                return Ok(None);
            }
            std::thread::sleep(LOOK);
            continue;
        }
        // The one who held it removes the file as it lets go: a lock on a file that is no
        // longer there is nobody's turn.
        let here = fs::metadata(&path).ok().map(|there| (there.dev(), there.ino()));
        let held = lock.metadata()?;
        if here != Some((held.dev(), held.ino())) {
            continue;
        }
        let holder = Holder {
            pid: std::process::id(),
            purpose: purpose.to_owned(),
            since: provable_steps::timestamp(SystemTime::now()),
        };
        say(&mut lock, serde_json::to_vec(&holder).expect("plain data"))?;
        return Ok(Some(KeyTurn {
            waited: waited_for.is_some().then(|| started.elapsed().as_secs_f64()),
            holder: waited_for.flatten(),
            path,
            _lock: lock,
        }));
    }
}

/// A machine-wide lock a check holds while its command runs.
#[derive(Debug)]
pub struct Exclusive {
    pub name: String,
    /// How long the check waited for it, when another held it.
    pub waited: Option<f64>,
    /// Who held it then, as the holder wrote it: its run, check and checkout.
    pub holder: Option<String>,
    /// Given to the check's command too, so that it is held while any of that runs.
    pub lock: Held,
}

/// Why the locks of a check were not taken.
#[derive(Debug)]
pub enum ExclusiveError {
    /// A name that cannot name a lock.
    Name(String),
    /// The run was interrupted while it waited for the lock of this name.
    Interrupted(String),
    Io(String, io::Error),
}

/// Say that a step waits for `what` of the machine in `folder`, and give whom it waits for.
/// One held `at_the_gate` waits for the exclusive check that holds it, which waits in turn for
/// the steps that hold the machine: both are said, the exclusive one first.
fn said_wait(folder: &Path, what: &str, at_the_gate: bool) -> Vec<String> {
    let holders = notes_in(&folder.join("held"));
    let exclusive = match at_the_gate {
        true => notes_in(&folder.join("waiting")),
        false => vec![],
    };
    match exclusive.is_empty() {
        true => eprintln!("provable: waiting for {what}, held by {}", holders.join("; ")),
        false => eprintln!(
            "provable: waiting for an exclusive check ({}), which waits for {}",
            exclusive.join("; "),
            match holders.is_empty() {
                true => "nothing now".to_owned(),
                false => holders.join("; "),
            }
        ),
    }
    exclusive.into_iter().chain(holders).collect()
}

/// Who holds the named lock at `path`, as the holder wrote itself there.
fn said_holder(path: &Path) -> String {
    let said = fs::read_to_string(path).unwrap_or_default();
    let mut lines = said.lines();
    let holder = lines.next().unwrap_or_default();
    let left = lines.next().and_then(|pid| pid.parse().ok()).map_or("", since_left);
    format!("{holder}{left}")
}

/// The file of each lock that `names` name (`<cache>/locks/exclusive-<name>`), once each and
/// in sorted order, open to be locked.
fn named_locks<'a>(cache: &Path, names: &'a [String]) -> Result<Vec<(&'a String, PathBuf, fs::File)>, ExclusiveError> {
    let mut names: Vec<&String> = names.iter().collect();
    names.sort();
    names.dedup();
    let plain = |name: &str| {
        !name.is_empty()
            && !name.starts_with('.')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    };
    if let Some(name) = names.iter().find(|name| !plain(name)) {
        return Err(ExclusiveError::Name((*name).clone()));
    }
    let opened = names.into_iter().map(|name| {
        let io = |error| ExclusiveError::Io(name.clone(), error);
        let folder = cache.join("locks");
        fs::create_dir_all(&folder).map_err(io)?;
        let path = folder.join(format!("exclusive-{name}"));
        let file = lock_file(&path).map_err(io)?;
        Ok((name, path, file))
    });
    opened.collect()
}

/// What [`together`] took: the machine, shared; the locks named; and what else was asked for.
#[derive(Debug)]
pub struct Together<T> {
    pub machine: Machine,
    pub exclusive: Vec<Exclusive>,
    pub others: T,
}

/// Take the machine, shared, the lock of each of `names`, and what `others` takes, all at one
/// moment or none of them: while one is held by another, this holds nothing, so that whoever
/// needs only what is free has it. `others` gives none when what it takes is held, which it
/// says itself, and lets go of what it took.
///
/// Nothing here waits with a lock in hand, so it cannot be one of those that wait for each
/// other in a circle, whatever order the rest take theirs in. And nothing keeps a place for
/// it: others may take what it needs, one after another, for as long as they come.
pub fn together<T>(
    cache: &Path,
    names: &[String],
    holder: &str,
    interrupted: Option<&AtomicBool>,
    others: &mut dyn FnMut() -> Option<T>,
) -> Result<Together<T>, ExclusiveError> {
    let machine_failed = |error| ExclusiveError::Io("machine".into(), error);
    let folder = cache.join("machine");
    let notes = folder.join("held");
    fs::create_dir_all(&notes).map_err(machine_failed)?;
    let open = |name: &str| lock_file(&folder.join(name)).map_err(machine_failed);
    let (gate, lock) = (open("gate")?, open("machine")?);
    let mut named = named_locks(cache, names)?;
    // When each was first found held, and by whom.
    let mut machine_waited: Option<(Instant, Vec<String>)> = None;
    let mut waited: Vec<Option<(Instant, String)>> = named.iter().map(|_| None).collect();
    let mut once = || -> Result<Option<(Held, Vec<Held>, T)>, ExclusiveError> {
        let mut taking = vec![];
        for (at, (name, path, file)) in named.iter().enumerate() {
            let io = |error| ExclusiveError::Io((*name).clone(), error);
            if !taken(file.try_lock()).map_err(io)? {
                waited[at].get_or_insert_with(|| {
                    let other = said_holder(path);
                    eprintln!("provable: waiting for the lock {name:?}, held by {other}");
                    (Instant::now(), other)
                });
                return Ok(None);
            }
            taking.push(Held::new(file.try_clone().map_err(io)?));
        }
        let Some(others) = others() else {
            return Ok(None);
        };
        // The gate is passed through: an exclusive step holds it while it waits and runs.
        let mut passed = false;
        if taken(gate.try_lock_shared()).map_err(machine_failed)? {
            passed = taken(lock.try_lock_shared()).map_err(machine_failed)?;
            let _ = gate.unlock();
        }
        if !passed {
            machine_waited.get_or_insert_with(|| (Instant::now(), said_wait(&folder, "an exclusive check", true)));
            return Ok(None);
        }
        let machine = Held::new(lock.try_clone().map_err(machine_failed)?);
        Ok(Some((machine, taking, others)))
    };
    let (machine, taking, others) = loop {
        if let Some(all) = once()? {
            break all;
        }
        if interrupted_by(interrupted) {
            let first = waited.iter().position(Option::is_some);
            let name = first.map_or("machine", |at| named[at].0);
            return Err(ExclusiveError::Interrupted(name.to_owned()));
        }
        std::thread::sleep(LOOK);
    };
    for (name, _, file) in &mut named {
        say(file, format!("{holder}\n{}\n", std::process::id()))
            .map_err(|error| ExclusiveError::Io(name.clone(), error))?;
    }
    let since = |at: &Instant| at.elapsed().as_secs_f64();
    let exclusive = named.iter().zip(taking).zip(waited);
    Ok(Together {
        machine: Machine {
            exclusive: false,
            waited: machine_waited.as_ref().map(|(at, _)| since(at)),
            waited_for: machine_waited.map(|(_, holders)| holders).unwrap_or_default(),
            note: Note::write(&notes, holder).map_err(machine_failed)?,
            lock: machine,
            gate: None,
        },
        exclusive: exclusive
            .map(|(((name, _, _), lock), waited)| Exclusive {
                name: (*name).clone(),
                waited: waited.as_ref().map(|(at, _)| since(at)),
                holder: waited.map(|(_, holder)| holder),
                lock,
            })
            .collect(),
        others,
    })
}
