//! The programs that run in the kernel (`bpf/collector.bpf.c`): loaded once, when the daemon
//! starts, and attached only while a tree is followed. With no tree followed nothing of the
//! collector's runs in the kernel.
//!
//! Loading asks the kernel to check each program, which needs CAP_BPF and CAP_PERFMON and a
//! kernel that describes its own types (`/sys/kernel/btf/vmlinux`). The error, when there
//! is one, is what an asker is told.

use crate::energy::Energy;
use aya::maps::{HashMap, Map, MapData, PerCpuArray, PerCpuValues, RingBuf};
use aya::programs::fexit::FExitLinkId;
use aya::programs::kprobe::KProbeLinkId;
use aya::programs::tp_btf::BtfTracePointLinkId;
use aya::programs::{BtfTracePoint, FExit, KProbe};
use aya::{Btf, Ebpf, EbpfLoader};
use provable_observe::usage::{Counts, Ran};
use std::collections::BTreeMap;
use std::fs::File;
use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering};

/// The object build.rs compiled.
static PROGRAMS: &[u8] = aya::include_bytes_aligned!(concat!(env!("OUT_DIR"), "/collector.bpf.o"));

/// The programs that run at a function's start, by the function: none of these is passed
/// over. What each function is, is said where its program is. In the order they are attached:
/// a file must be seen to be asked for before how that came out is.
const STARTS: [(&str, &str); 6] = [
    ("on_fork", "wake_up_new_task"),
    ("on_exec", "security_bprm_committed_creds"),
    ("on_exit", "exit_fs"),
    ("on_unseen", "putname"),
    ("on_look_asked", "filename_lookup"),
    ("on_open_begun", "security_file_open"),
];
/// The one that runs at the start of whichever function every open goes through
/// ([`OPENS_FAILED`]).
const OPEN_ASKED: &str = "on_open_asked";
/// How many times the counts of time are read at most, for a reading during which no task
/// switched.
const READINGS: usize = 4;
/// The one that counts time, attached only for a watch that asked what the tree uses: it
/// runs at every switch of tasks on the machine.
const SWITCH: (&str, &str) = ("on_switch", "sched_switch");
/// The ones that count what is sent and received, by the kernel's function each follows: for
/// both kinds of address the internet has. Attached for the same watches. A kernel that does
/// not have them all in itself (one built without the second kind, or with it as a module)
/// has nothing counted, and a watch says so.
const NETWORK: [(&str, &str); 4] = [
    ("on_send", "inet_sendmsg"),
    ("on_send_6", "inet6_sendmsg"),
    ("on_receive", "inet_recvmsg"),
    ("on_receive_6", "inet6_recvmsg"),
];
/// The function every open goes through, by the program for the name a kernel gives it:
/// the first that the running kernel has is used.
const OPENS_FAILED: [(&str, &str); 2] = [
    ("on_open_failed", "do_file_open"),
    ("on_open_failed_before", "do_filp_open"),
];

/// How long a process has run and what it moved over the network, as the kernel keeps it
/// (`struct collector_ran`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RanFor {
    ns: u64,
    born_ns: u64,
    received: u64,
    sent: u64,
}
// SAFETY: four numbers, with no bytes between or after them.
unsafe impl aya::Pod for RanFor {}

/// What runs on a processor now, as the kernel keeps it (`struct collector_running`).
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Running {
    began_ns: u64,
    process: u32,
    idle: u32,
}
// SAFETY: three numbers, with no bytes between or after them.
unsafe impl aya::Pod for Running {}

/// Why the programs lose a record, in the order of `COLLECTOR_LOST_*`.
const LOSSES: [&str; 3] = [
    "the buffer did not take it",
    "neither how an asking came out nor its end was seen",
    "no room to note an asking",
];

/// The programs that may be passed over with nothing lost: how the asking for a file came out
/// is then not known, and that it was asked for is written all the same (`on_unseen`).
const COVERED: [&str; 4] = ["on_open", "on_look", OPENS_FAILED[0].0, OPENS_FAILED[1].0];

enum Link {
    Start(&'static str, KProbeLinkId),
    Function(&'static str, FExitLinkId),
    Tracepoint(&'static str, BtfTracePointLinkId),
}

pub struct Kernel {
    programs: Ebpf,
    followed: HashMap<MapData, u32, u8>,
    /// What each task asks for now (`struct note`): only taken away here, never read.
    notes: HashMap<MapData, u64, [u8; 24]>,
    records: RingBuf<MapData>,
    dropped: Dropped,
    /// What the kernel says of each program, read again each time.
    said: Vec<(String, File)>,
    /// How many had been lost in each way when the watch began.
    lost_before: Vec<u64>,
    /// How long each process of the tree ran, each processor's two counts of time, and
    /// when each processor last switched (`bpf/collector.bpf.c`).
    ran: HashMap<MapData, u32, RanFor>,
    busy: PerCpuArray<MapData, u64>,
    since: PerCpuArray<MapData, Running>,
    /// The program for opens that failed which this kernel took, and the function.
    open_failed: (&'static str, &'static str),
    /// Whether it took the programs that count what is sent and received.
    network: bool,
    links: Vec<Link>,
    /// The energy counters, open while a watch asks what the tree uses.
    energy: Option<Energy>,
    /// The processes whose time was read last and that were no longer followed then: read
    /// once more, they are taken out of the kernel's table.
    ended: std::collections::BTreeSet<u32>,
}

impl Kernel {
    /// Load the programs, with `buffer_bytes` for the records that wait to be read (a
    /// power of two, and a multiple of a page).
    pub fn load(buffer_bytes: u32) -> Result<Kernel, String> {
        let types = Btf::from_sys_fs().map_err(|error| format!("the kernel's types could not be read: {error}"))?;
        let mut programs = EbpfLoader::new()
            .btf(Some(&types))
            .map_max_entries("events", buffer_bytes)
            .load(PROGRAMS)
            .map_err(|error| format!("the kernel did not take the programs: {}", whole(&error)))?;
        for program in STARTS.map(|(program, _)| program).into_iter().chain([OPEN_ASKED]) {
            start_of(&mut programs, program)?
                .load()
                .map_err(|error| format!("the kernel did not take {program}: {}", whole(&error)))?;
        }
        let (program, tracepoint) = SWITCH;
        tracepoint_of(&mut programs, program)?
            .load(tracepoint, &types)
            .map_err(|error| format!("the kernel did not take {program} ({tracepoint}): {}", whole(&error)))?;
        function_of(&mut programs, "on_open")?
            .load("security_file_open", &types)
            .map_err(|error| {
                format!(
                    "the kernel did not take on_open (security_file_open): {}",
                    whole(&error)
                )
            })?;
        function_of(&mut programs, "on_look")?
            .load("filename_lookup", &types)
            .map_err(|error| format!("the kernel did not take on_look (filename_lookup): {}", whole(&error)))?;
        let mut refused = vec![];
        let mut open_failed = None;
        for (program, function) in OPENS_FAILED {
            match function_of(&mut programs, program)?.load(function, &types) {
                Ok(()) => {
                    open_failed = Some((program, function));
                    break;
                }
                Err(error) => refused.push(format!("{program} ({function}): {}", whole(&error))),
            }
        }
        let open_failed = open_failed.ok_or_else(|| {
            format!(
                "the kernel took no program for an open that failed: {}",
                refused.join("; ")
            )
        })?;
        let mut network = true;
        for (program, function) in NETWORK {
            if let Err(error) = function_of(&mut programs, program)?.load(function, &types) {
                eprintln!(
                    "provable-collector: what is sent and received is not counted: the kernel did not take {program} ({function}): {}",
                    whole(&error)
                );
                network = false;
                break;
            }
        }
        let map = |programs: &mut Ebpf, name: &str| {
            programs
                .take_map(name)
                .ok_or_else(|| format!("the programs have no map {name}"))
        };
        let followed = HashMap::try_from(map(&mut programs, "followed")?).map_err(|error| whole(&error))?;
        let notes = HashMap::try_from(map(&mut programs, "notes")?).map_err(|error| whole(&error))?;
        let records = RingBuf::try_from(map(&mut programs, "events")?).map_err(|error| whole(&error))?;
        let dropped = Dropped::of(map(&mut programs, "dropped")?)?;
        let ran = HashMap::try_from(map(&mut programs, "ran")?).map_err(|error| whole(&error))?;
        let busy = PerCpuArray::try_from(map(&mut programs, "busy")?).map_err(|error| whole(&error))?;
        let since = PerCpuArray::try_from(map(&mut programs, "since")?).map_err(|error| whole(&error))?;
        Ok(Kernel {
            said: said_of(&programs)?,
            lost_before: vec![],
            programs,
            followed,
            notes,
            records,
            dropped,
            ran,
            busy,
            since,
            open_failed,
            network,
            links: vec![],
            energy: None,
            ended: Default::default(),
        })
    }

    /// Follow `root` and every process that descends from it, from now. What is given back
    /// is each process that already descended from it, with the one that made it, in the
    /// order they were made: those are followed too. With `usage`, the time the tree runs
    /// and what it sends and receives are counted from now, and the energy counters are
    /// opened.
    pub fn follow(&mut self, root: u32, usage: bool) -> Result<Vec<(u32, u32)>, String> {
        self.release();
        self.lost_before = self.losses().map(|(_, count)| count).collect();
        self.followed
            .insert(root, 1, 0)
            .map_err(|error| format!("the process {root} could not be followed: {}", whole(&error)))?;
        if usage {
            if let Err(error) = self.count_from_nothing() {
                self.release();
                return Err(error);
            }
            self.energy = Some(Energy::open());
        }
        if let Err(error) = self.attach(usage) {
            self.release();
            return Err(error);
        }
        if usage && !visit_each_processor() {
            eprintln!(
                "provable-collector: it could not run on each processor in turn: a task that holds a processor is counted from when it next leaves it"
            );
        }
        // From here a process the tree makes is followed as it is made. One made before
        // this is found by what the system says of each process's parent.
        let already = descendants(root, &parents());
        for (process, _) in &already {
            let _ = self.followed.insert(*process, 1, 0);
        }
        Ok(already)
    }

    /// Put every count of time back to nothing: what an earlier watch counted is not this
    /// one's.
    fn count_from_nothing(&mut self) -> Result<(), String> {
        let processors = aya::util::nr_cpus().map_err(|(_, error)| format!("the processors: {error}"))?;
        let nothing = || PerCpuValues::try_from(vec![0u64; processors]).map_err(|error| whole(&error));
        let nobody = PerCpuValues::try_from(vec![Running::default(); processors]).map_err(|error| whole(&error))?;
        self.since.set(0, nobody, 0).map_err(|error| whole(&error))?;
        for place in 0..2 {
            self.busy.set(place, nothing()?, 0).map_err(|error| whole(&error))?;
        }
        let held: Vec<u32> = self.ran.keys().filter_map(Result::ok).collect();
        for process in held {
            let _ = self.ran.remove(&process);
        }
        self.ended.clear();
        Ok(())
    }

    /// The counters now, for a watch that asked what the tree uses.
    pub fn counts(&mut self) -> Option<Counts> {
        undisturbed(|| self.counts_read())
    }

    fn counts_read(&mut self) -> Option<Counts> {
        let energy = self.energy.as_mut()?;
        let (cores, package) = energy.read();
        // The counts are several, and are not read in one instant. They change only when
        // tasks switch, so they are read again when a switch was seen on any processor
        // meanwhile: what is kept was all true at one moment. On a machine that switches
        // too often for that the last reading is kept; the stretches that ended while it
        // was read are short there, and are in the next reading.
        let began =
            |running: &PerCpuValues<Running>| -> Vec<u64> { running.iter().map(|running| running.began_ns).collect() };
        let mut before = self.since.get(&0, 0).ok()?;
        let mut tries = 0;
        let (mut ran, mut busy, running, now_ns) = loop {
            let ran: BTreeMap<u32, RanFor> = self.ran.iter().filter_map(Result::ok).collect();
            let places = |place: u32| self.busy.get(&place, 0).ok();
            let (all, tree) = (places(0)?, places(1)?);
            let busy: Vec<[u64; 2]> = all.iter().zip(tree.iter()).map(|(all, tree)| [*all, *tree]).collect();
            let running = self.since.get(&0, 0).ok()?;
            let now_ns = kernel_ns();
            tries += 1;
            if tries == READINGS || began(&before) == began(&running) {
                break (ran, busy, running, now_ns);
            }
            before = running;
        };
        // The kernel counts a stretch when it ends. The one that goes on now, on each
        // processor, is added here: a task that holds a processor for seconds is counted
        // while it does.
        for (processor, running) in running.iter().enumerate() {
            if running.began_ns == 0 || running.idle != 0 {
                continue;
            }
            let so_far = now_ns.saturating_sub(running.began_ns);
            let Some(busy) = busy.get_mut(processor) else {
                continue;
            };
            busy[0] += so_far;
            if !ran.contains_key(&running.process) && self.followed.get(&running.process, 0).is_err() {
                continue;
            }
            busy[1] += so_far;
            let of = ran.entry(running.process).or_insert(RanFor {
                born_ns: running.began_ns,
                ..RanFor::default()
            });
            of.ns += so_far;
        }
        // A process that has ended is read once after its end, for its last moments, and
        // then no longer kept: its number may be given to another.
        let ended: std::collections::BTreeSet<u32> = ran
            .keys()
            .copied()
            .filter(|process| self.followed.get(process, 0).is_err())
            .collect();
        for process in ended.intersection(&self.ended) {
            let _ = self.ran.remove(process);
        }
        self.ended = ended;
        let ran = ran
            .into_iter()
            .map(|(process, of)| Ran {
                process,
                born_ns: of.born_ns,
                ns: of.ns,
                received: of.received,
                sent: of.sent,
            })
            .collect();
        Some(Counts {
            ran,
            busy,
            cores,
            package,
            network: self.network,
        })
    }

    fn attach(&mut self, usage: bool) -> Result<(), String> {
        for (program, function) in STARTS.into_iter().chain([(OPEN_ASKED, self.open_failed.1)]) {
            let link = start_of(&mut self.programs, program)?
                .attach(function, 0)
                .map_err(|error| format!("{program} could not be attached to {function}: {}", whole(&error)))?;
            self.links.push(Link::Start(program, link));
        }
        if let Some((program, tracepoint)) = usage.then_some(SWITCH) {
            let link = tracepoint_of(&mut self.programs, program)?
                .attach()
                .map_err(|error| format!("{program} could not be attached to {tracepoint}: {}", whole(&error)))?;
            self.links.push(Link::Tracepoint(program, link));
        }
        let network = NETWORK
            .into_iter()
            .filter(|_| usage && self.network)
            .map(|(program, _)| program);
        for program in ["on_open", "on_look", self.open_failed.0].into_iter().chain(network) {
            let link = function_of(&mut self.programs, program)?
                .attach()
                .map_err(|error| format!("{program} could not be attached: {}", whole(&error)))?;
            self.links.push(Link::Function(program, link));
        }
        Ok(())
    }

    /// Stop following: nothing of the collector's runs in the kernel after this, and no
    /// process is held as followed.
    pub fn release(&mut self) {
        self.energy = None;
        for link in std::mem::take(&mut self.links) {
            match link {
                Link::Start(program, link) => {
                    if let Ok(program) = start_of(&mut self.programs, program) {
                        let _ = program.detach(link);
                    }
                }
                Link::Function(program, link) => {
                    if let Ok(program) = function_of(&mut self.programs, program) {
                        let _ = program.detach(link);
                    }
                }
                Link::Tracepoint(program, link) => {
                    if let Ok(program) = tracepoint_of(&mut self.programs, program) {
                        let _ = program.detach(link);
                    }
                }
            }
        }
        // The lines say how many a run lost. Which way they were lost is for whoever reads
        // the collector's own log.
        let lost: Vec<String> = self
            .losses()
            .zip(&self.lost_before)
            .filter(|((_, now), before)| now > before)
            .map(|((why, now), before)| format!("{why}: {}", now - before))
            .collect();
        if !lost.is_empty() {
            eprintln!("provable-collector: a watch lost records ({})", lost.join(", "));
        }
        self.lost_before = vec![];
        let held: Vec<u32> = self.followed.keys().filter_map(Result::ok).collect();
        for process in held {
            let _ = self.followed.remove(&process);
        }
        let held: Vec<u64> = self.notes.keys().filter_map(Result::ok).collect();
        for task in held {
            let _ = self.notes.remove(&task);
        }
    }

    /// What wakes a reader when a record waits.
    pub fn waits_on(&self) -> RawFd {
        self.records.as_raw_fd()
    }

    /// Give each record that waits to `read`, in the order the kernel wrote them. How many
    /// there were.
    pub fn read(&mut self, mut read: impl FnMut(&[u8])) -> usize {
        let mut count = 0;
        while let Some(record) = self.records.next() {
            read(&record);
            count += 1;
        }
        count
    }

    /// How many records the kernel has dropped since the programs were loaded: those it did
    /// not take into the buffer, those that were asked for by a name nothing was seen of
    /// after, and each time it passed over a program with nothing to make up for it
    /// ([`COVERED`]). It does not say for whom it passed over one, so what is counted may be
    /// another tree's.
    pub fn dropped(&self) -> u64 {
        self.losses().map(|(_, count)| count).sum()
    }

    /// Each way a record is lost, with how many have been.
    fn losses(&self) -> impl Iterator<Item = (&str, u64)> {
        let counted = LOSSES.into_iter().zip(self.dropped.read());
        let passed_over = self
            .said
            .iter()
            .map(|(program, said)| (program.as_str(), passed_over(said)));
        counted.chain(passed_over)
    }
}

/// The kernel's count of what was lost in each way (`dropped`), where it lies in memory.
struct Dropped {
    counts: std::ptr::NonNull<AtomicU64>,
}

impl Dropped {
    const BYTES: usize = LOSSES.len() * size_of::<AtomicU64>();

    fn of(map: Map) -> Result<Dropped, String> {
        let Map::Array(map) = map else {
            return Err("the count of what is lost is no array".into());
        };
        // SAFETY: a new place in memory is asked for, that can only be read. It stays after
        // the map's own handle is closed.
        let at = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                Self::BYTES,
                libc::PROT_READ,
                libc::MAP_SHARED,
                map.fd().as_fd().as_raw_fd(),
                0,
            )
        };
        match std::ptr::NonNull::new(at.cast()) {
            Some(counts) if at != libc::MAP_FAILED => Ok(Dropped { counts }),
            _ => Err(format!(
                "the count of what is lost could not be read: {}",
                std::io::Error::last_os_error()
            )),
        }
    }

    fn read(&self) -> [u64; LOSSES.len()] {
        std::array::from_fn(|place| {
            // SAFETY: the kernel keeps this many counts here, each of 8 bytes, and they are
            // there until this is dropped.
            unsafe { self.counts.add(place).as_ref() }.load(Ordering::Relaxed)
        })
    }
}

impl Drop for Dropped {
    fn drop(&mut self) {
        // SAFETY: the place `of` was given, which nothing refers to any more.
        unsafe { libc::munmap(self.counts.as_ptr().cast(), Self::BYTES) };
    }
}

/// What the kernel says of each program that loses something when it is passed over.
fn said_of(programs: &Ebpf) -> Result<Vec<(String, File)>, String> {
    programs
        .programs()
        .filter(|(name, _)| !COVERED.contains(name))
        // One that the kernel did not take is not loaded.
        .filter_map(|(name, program)| Some((name, program.fd().ok()?)))
        .map(|(name, program)| {
            let path = format!("/proc/self/fdinfo/{}", program.as_fd().as_raw_fd());
            let said = File::open(&path).map_err(|error| format!("{path}: {error}"))?;
            passed_over_in(&text_of(&said))
                .map(|_| (format!("{name} was passed over"), said))
                .ok_or_else(|| format!("{path} does not say how often the kernel passed over a program"))
        })
        .collect()
}

fn text_of(said: &File) -> String {
    let mut text = [0u8; 1024];
    let read = said.read_at(&mut text, 0).unwrap_or(0);
    String::from_utf8_lossy(&text[..read]).into_owned()
}

fn passed_over(said: &File) -> u64 {
    passed_over_in(&text_of(said)).unwrap_or(0)
}

/// How often the kernel passed over a program, in what it says of it.
fn passed_over_in(said: &str) -> Option<u64> {
    said.lines()
        .find_map(|line| line.strip_prefix("recursion_misses:"))?
        .trim()
        .parse()
        .ok()
}

fn start_of<'a>(programs: &'a mut Ebpf, name: &str) -> Result<&'a mut KProbe, String> {
    programs
        .program_mut(name)
        .ok_or_else(|| format!("the programs have no {name}"))?
        .try_into()
        .map_err(|error: aya::programs::ProgramError| format!("{name}: {error}"))
}

fn tracepoint_of<'a>(programs: &'a mut Ebpf, name: &str) -> Result<&'a mut BtfTracePoint, String> {
    programs
        .program_mut(name)
        .ok_or_else(|| format!("the programs have no {name}"))?
        .try_into()
        .map_err(|error: aya::programs::ProgramError| format!("{name}: {error}"))
}

fn function_of<'a>(programs: &'a mut Ebpf, name: &str) -> Result<&'a mut FExit, String> {
    programs
        .program_mut(name)
        .ok_or_else(|| format!("the programs have no {name}"))?
        .try_into()
        .map_err(|error: aya::programs::ProgramError| format!("{name}: {error}"))
}

/// An error with every cause under it: the kernel's reason is the last.
fn whole(error: &dyn std::error::Error) -> String {
    let mut said = error.to_string();
    let mut under = error.source();
    while let Some(cause) = under {
        let cause_said = cause.to_string();
        if !said.contains(&cause_said) {
            said.push_str(": ");
            said.push_str(&cause_said);
        }
        under = cause.source();
    }
    // A verifier's log is long: its end says what was refused.
    let lines: Vec<&str> = said.lines().collect();
    if lines.len() > 12 {
        format!("{} … {}", lines[0], lines[lines.len() - 10..].join(" | "))
    } else {
        lines.join(" | ")
    }
}

/// The kernel's clock, as its programs read it: nanoseconds since the machine started,
/// not counting while it slept.
fn kernel_ns() -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `time` is a timespec of this function's own.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

/// Do `read` without losing the processor to an ordinary task. While the kernel answers a
/// call that reads a map, it passes over the programs at a function's start on that
/// processor: a moment when the call is let run, and as long as others have the processor
/// when it is not. Where this may not be asked, `read` is done all the same, and what is
/// passed over is counted.
fn undisturbed<T>(read: impl FnOnce() -> T) -> T {
    static SAID: std::sync::Once = std::sync::Once::new();
    let scheduled = |policy, sched_priority| {
        let asked = libc::sched_param { sched_priority };
        // SAFETY: `asked` is this function's own; 0 is this thread.
        match unsafe { libc::sched_setscheduler(0, policy, &asked) } {
            0 => Ok(()),
            _ => Err(std::io::Error::last_os_error()),
        }
    };
    let first = scheduled(libc::SCHED_FIFO, 1);
    let done = read();
    let after = first.and_then(|()| scheduled(libc::SCHED_OTHER, 0));
    if let Err(error) = after {
        SAID.call_once(|| {
            eprintln!("provable-collector: it could not ask to keep its processor while it reads its counts: {error}");
        });
    }
    done
}

/// Run for a moment on each processor this thread may run on, and then where it might
/// before. The kernel learns what runs on a processor when tasks switch there, and a
/// processor that one task holds may not switch for a long time: this thread arriving is
/// a switch, so the count begins on every processor at once. It takes a processor from
/// whatever ran there for as long as arriving and leaving take. Whether it ran on each.
fn visit_each_processor() -> bool {
    // SAFETY: both sets are this function's own, of the size given; 0 is this thread.
    unsafe {
        let mut may: libc::cpu_set_t = std::mem::zeroed();
        let size = size_of::<libc::cpu_set_t>();
        if libc::sched_getaffinity(0, size, &mut may) != 0 {
            return false;
        }
        let mut visited = true;
        for processor in 0..libc::CPU_SETSIZE as usize {
            if !libc::CPU_ISSET(processor, &may) {
                continue;
            }
            let mut one: libc::cpu_set_t = std::mem::zeroed();
            libc::CPU_SET(processor, &mut one);
            visited &= libc::sched_setaffinity(0, size, &one) == 0;
        }
        libc::sched_setaffinity(0, size, &may);
        visited
    }
}

/// Each process of the system with the process that made it (or took it over), from what
/// `/proc` says: `/proc/<pid>/stat` holds the parent after the program's name, which is in
/// brackets and may itself hold brackets and spaces.
fn parents() -> BTreeMap<u32, u32> {
    let mut parents = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return parents;
    };
    for entry in entries.flatten() {
        let Some(process) = entry.file_name().to_str().and_then(|name| name.parse::<u32>().ok()) else {
            continue;
        };
        if let Some(parent) = std::fs::read_to_string(entry.path().join("stat"))
            .ok()
            .and_then(|stat| parent_in(&stat))
        {
            parents.insert(process, parent);
        }
    }
    parents
}

/// The parent in the text of a `/proc/<pid>/stat`.
pub(crate) fn parent_in(stat: &str) -> Option<u32> {
    let after_name = &stat[stat.rfind(')')? + 1..];
    after_name.split_whitespace().nth(1)?.parse().ok()
}

/// The processes that descend from `root`, each with its parent, a parent before its
/// children.
pub(crate) fn descendants(root: u32, parents: &BTreeMap<u32, u32>) -> Vec<(u32, u32)> {
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for (process, parent) in parents {
        children.entry(*parent).or_default().push(*process);
    }
    let mut found = vec![];
    let mut seen = std::collections::BTreeSet::from([root]);
    let mut next = vec![root];
    while let Some(parent) = next.pop() {
        for child in children.get(&parent).into_iter().flatten() {
            if seen.insert(*child) {
                found.push((*child, parent));
                next.push(*child);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parent_is_read_past_a_name_with_brackets_and_spaces() {
        assert_eq!(parent_in("41 (tool) S 7 41 41 0 -1"), Some(7));
        assert_eq!(parent_in("41 (a (b) c) d) R 12 41 41 0 -1"), Some(12));
        assert_eq!(parent_in("41 (tool"), None);
        assert_eq!(parent_in(""), None);
    }

    #[test]
    fn how_often_a_program_was_passed_over_is_read_from_what_the_kernel_says() {
        let said = "pos:\t0\nprog_type:\t26\nrun_cnt:\t0\nrecursion_misses:\t41\nverified_insns:\t7\n";
        assert_eq!(passed_over_in(said), Some(41));
        assert_eq!(passed_over_in("pos:\t0\n"), None);
    }

    #[test]
    fn descendants_are_every_process_under_the_root_and_no_other() {
        let parents = BTreeMap::from([(1, 0), (10, 1), (11, 10), (12, 10), (13, 12), (20, 1), (21, 20)]);
        let mut found = descendants(10, &parents);
        // A parent comes before its children.
        let place = |process: u32| found.iter().position(|(found, _)| *found == process).unwrap();
        assert!(place(12) < place(13));
        found.sort_unstable();
        assert_eq!(found, [(11, 10), (12, 10), (13, 12)]);
        assert_eq!(descendants(21, &parents), []);
        // A system that says a process is its own ancestor is not walked for ever.
        let looped = BTreeMap::from([(5, 6), (6, 5)]);
        assert_eq!(descendants(5, &looped), [(6, 5)]);
    }
}
