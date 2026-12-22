//! The programs that run in the kernel (`bpf/collector.bpf.c`): loaded once, when the daemon
//! starts, and attached only while a tree is followed. With no tree followed nothing of the
//! collector's runs in the kernel.
//!
//! Loading asks the kernel to check each program, which needs CAP_BPF and CAP_PERFMON and a
//! kernel that describes its own types (`/sys/kernel/btf/vmlinux`). The error, when there
//! is one, is what an asker is told.

use crate::energy::Energy;
use aya::maps::{HashMap, MapData, PerCpuArray, PerCpuValues, RingBuf};
use aya::programs::fexit::FExitLinkId;
use aya::programs::tp_btf::BtfTracePointLinkId;
use aya::programs::{BtfTracePoint, FExit};
use aya::{Btf, Ebpf, EbpfLoader};
use provable_observe::usage::{Counts, Ran};
use std::collections::BTreeMap;
use std::os::fd::{AsRawFd, RawFd};

/// The object build.rs compiled.
static PROGRAMS: &[u8] = aya::include_bytes_aligned!(concat!(env!("OUT_DIR"), "/collector.bpf.o"));

/// The tracepoints, by program.
const TRACEPOINTS: [(&str, &str); 3] = [
    ("on_fork", "sched_process_fork"),
    ("on_exec", "sched_process_exec"),
    ("on_exit", "sched_process_exit"),
];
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

enum Link {
    Function(&'static str, FExitLinkId),
    Tracepoint(&'static str, BtfTracePointLinkId),
}

pub struct Kernel {
    programs: Ebpf,
    followed: HashMap<MapData, u32, u8>,
    records: RingBuf<MapData>,
    dropped: PerCpuArray<MapData, u64>,
    /// How long each process of the tree ran, each processor's two counts of time, and
    /// when each processor last switched (`bpf/collector.bpf.c`).
    ran: HashMap<MapData, u32, RanFor>,
    busy: PerCpuArray<MapData, u64>,
    since: PerCpuArray<MapData, Running>,
    /// The program for opens that failed which this kernel took.
    open_failed: &'static str,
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
        for (program, tracepoint) in TRACEPOINTS.into_iter().chain([SWITCH]) {
            tracepoint_of(&mut programs, program)?
                .load(tracepoint, &types)
                .map_err(|error| format!("the kernel did not take {program} ({tracepoint}): {}", whole(&error)))?;
        }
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
                    open_failed = Some(program);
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
        let records = RingBuf::try_from(map(&mut programs, "events")?).map_err(|error| whole(&error))?;
        let dropped = PerCpuArray::try_from(map(&mut programs, "dropped")?).map_err(|error| whole(&error))?;
        let ran = HashMap::try_from(map(&mut programs, "ran")?).map_err(|error| whole(&error))?;
        let busy = PerCpuArray::try_from(map(&mut programs, "busy")?).map_err(|error| whole(&error))?;
        let since = PerCpuArray::try_from(map(&mut programs, "since")?).map_err(|error| whole(&error))?;
        Ok(Kernel {
            programs,
            followed,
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
        for (program, tracepoint) in TRACEPOINTS.into_iter().chain(usage.then_some(SWITCH)) {
            let link = tracepoint_of(&mut self.programs, program)?
                .attach()
                .map_err(|error| format!("{program} could not be attached to {tracepoint}: {}", whole(&error)))?;
            self.links.push(Link::Tracepoint(program, link));
        }
        let network = NETWORK
            .into_iter()
            .filter(|_| usage && self.network)
            .map(|(program, _)| program);
        for program in ["on_open", "on_look", self.open_failed].into_iter().chain(network) {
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
        let held: Vec<u32> = self.followed.keys().filter_map(Result::ok).collect();
        for process in held {
            let _ = self.followed.remove(&process);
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

    /// How many records the kernel has dropped since the programs were loaded.
    pub fn dropped(&self) -> u64 {
        self.dropped.get(&0, 0).map_or(0, |each| each.iter().sum())
    }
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
