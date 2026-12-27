//! What macOS says of the whole machine: its processors and memory from Mach, its disks and
//! graphics processors from the registry of its devices, and each process from libproc. All
//! of it is what the system tells any user, who is told nothing of other users' processes.
//!
//! None of these has a safe wrapper, so this is the second module of provable that holds
//! `unsafe` code, beside `follow_macos`.
#![allow(unsafe_code)]

use super::{Memory, Process, Processes, Totals};
use crate::follow::{self, USAGE_WORDS};
use std::ffi::{CStr, c_char, c_void};
use std::sync::OnceLock;

unsafe extern "C" {
    /// The port that answers for this machine. Each call takes one more right to it.
    fn mach_host_self() -> u32;
    /// The machine's counts of the kind `flavor`, written to `out` as 32-bit words, of which
    /// `count` says how many there is room for, and then how many were written; 0 if done.
    fn host_statistics64(host: u32, flavor: i32, out: *mut u32, count: *mut u32) -> i32;
    /// libproc: every process's id, written to `buffer`; how many.
    fn proc_listallpids(buffer: *mut c_void, size: i32) -> i32;
    /// libproc: what `flavor` names of the process, written to `buffer`; the bytes written.
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut c_void, size: i32) -> i32;
}

/// A reference to an object of Core Foundation; null for none.
type Object = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: Object);
    fn CFStringCreateWithCString(allocator: Object, text: *const c_char, encoding: u32) -> Object;
    fn CFDictionaryGetValue(dictionary: Object, key: Object) -> Object;
    fn CFDictionaryGetTypeID() -> usize;
    fn CFNumberGetTypeID() -> usize;
    fn CFGetTypeID(object: Object) -> usize;
    fn CFNumberGetValue(number: Object, kind: isize, value: *mut c_void) -> u8;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(class: *const c_char) -> *mut c_void;
    /// Every service `matching` describes, which this takes over; 0 if done.
    fn IOServiceGetMatchingServices(port: u32, matching: *mut c_void, found: *mut u32) -> i32;
    fn IOIteratorNext(iterator: u32) -> u32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IORegistryEntryCreateCFProperty(entry: u32, key: Object, allocator: Object, options: u32) -> Object;
}

const HOST_CPU_LOAD_INFO: i32 = 3;
const HOST_VM_INFO64: i32 = 4;
const PROC_PIDTBSDINFO: i32 = 3;
const UTF_8: u32 = 0x0800_0100;
const SIGNED_64: isize = 4;
/// How many ticks of processor time the system counts in a second.
const TICKS: f64 = 100.0;

pub fn totals() -> Totals {
    let (busy, all) = processors().unwrap_or_default();
    // Bytes of a disk's traffic are counted by the driver that moves them.
    let disks = devices(
        c"IOBlockStorageDriver",
        c"Statistics",
        [c"Bytes (Read)", c"Bytes (Write)"],
    );
    let gpus = devices(c"IOAccelerator", c"PerformanceStatistics", [c"Device Utilization %"]);
    let bytes = |at: usize| disks.iter().map(|disk| u64::try_from(disk[at]).unwrap_or(0)).sum();
    Totals {
        busy,
        all,
        processors: std::thread::available_parallelism().map_or(0, |count| count.get()),
        memory: memory(),
        disk: (!disks.is_empty()).then(|| (bytes(0), bytes(1))),
        gpu: gpus
            .iter()
            .map(|[percent]| (*percent as f64 / 100.0).clamp(0.0, 1.0))
            .reduce(f64::max),
    }
}

/// The machine's counts of the kind `flavor`, as many as `N` words of 64 bits hold.
fn host<const N: usize>(flavor: i32) -> Option<[u64; N]> {
    static HOST: OnceLock<u32> = OnceLock::new();
    // SAFETY: it takes nothing, and is asked once, so it takes one right to the port.
    let host = *HOST.get_or_init(|| unsafe { mach_host_self() });
    let mut words = [0u64; N];
    let mut count = u32::try_from(N * 2).expect("fits");
    // SAFETY: `words` is valid for writes of `count` words of 32 bits, is aligned for every
    // field of the structures asked for, and with `count` outlives the call.
    let failed = unsafe { host_statistics64(host, flavor, words.as_mut_ptr().cast(), &mut count) };
    (failed == 0).then_some(words)
}

/// The two words of 32 bits that `word` holds, in order: Macs are little-endian.
fn halves(word: u64) -> [u64; 2] {
    [word & 0xffff_ffff, word >> 32]
}

/// The time every processor worked, and all of it. The system counts each kind of time in 32
/// bits, which start again after some months of a machine's running: a command that ran then
/// has no numbers.
fn processors() -> Option<(f64, f64)> {
    let [first, second] = host::<2>(HOST_CPU_LOAD_INFO)?;
    let ([user, system], [idle, nice]) = (halves(first), halves(second));
    let busy = (user + system + nice) as f64 / TICKS;
    Some((busy, busy + idle as f64 / TICKS))
}

/// The machine's memory, counted as the system's own Activity Monitor does: what programs
/// allocated and cannot be dropped, what may not be moved, and what is held compressed.
fn memory() -> Option<Memory> {
    // `vm_statistics64` of `<mach/vm_statistics.h>`: 152 bytes.
    let words = host::<19>(HOST_VM_INFO64)?;
    let [_, wired] = halves(words[1]);
    let [purgeable, _] = halves(words[11]);
    let [compressed, _] = halves(words[16]);
    let [_, allocated] = halves(words[17]);
    let page = rustix::param::page_size() as u64;
    Some(Memory {
        total: follow::number(c"hw.memsize")?,
        used: (allocated.saturating_sub(purgeable) + wired + compressed) * page,
        returned: words[14] * page,
        moved_out: words[15] * page,
        waited: None,
    })
}

/// An object this module owns, given back when it is dropped.
struct Owned(Object);

impl Owned {
    fn some(object: Object) -> Option<Owned> {
        (!object.is_null()).then_some(Owned(object))
    }

    fn text(text: &CStr) -> Option<Owned> {
        // SAFETY: `text` ends in a zero and outlives the call, which copies it.
        Owned::some(unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), UTF_8) })
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: it is not null, and this holds the one reference it was made with.
        unsafe { CFRelease(self.0) }
    }
}

/// The numbers `names` that each device of `class` says in its dictionary `property`. A
/// device that does not say all of them is left out.
fn devices<const N: usize>(class: &CStr, property: &CStr, names: [&CStr; N]) -> Vec<[i64; N]> {
    let mut found = vec![];
    let (Some(property), Some(names)) = (
        Owned::text(property),
        names.into_iter().map(Owned::text).collect::<Option<Vec<_>>>(),
    ) else {
        return found;
    };
    let mut each = 0;
    // SAFETY: `class` ends in a zero; the description made of it is taken over by the second
    // call, null or not, and `each` is valid for the write.
    let failed = unsafe { IOServiceGetMatchingServices(0, IOServiceMatching(class.as_ptr()), &mut each) };
    if failed != 0 {
        return found;
    }
    loop {
        // SAFETY: `each` is an iterator, released only below.
        let device = unsafe { IOIteratorNext(each) };
        if device == 0 {
            break;
        }
        // SAFETY: `device` and `property` are live, and what is returned is this module's.
        let said = Owned::some(unsafe { IORegistryEntryCreateCFProperty(device, property.0, std::ptr::null(), 0) });
        let numbers: Option<Vec<i64>> = said.and_then(|said| names.iter().map(|name| number(&said, name)).collect());
        found.extend(numbers.and_then(|numbers| <[i64; N]>::try_from(numbers).ok()));
        // SAFETY: the iterator gave this device to this module, which is done with it.
        unsafe { IOObjectRelease(device) };
    }
    // SAFETY: as for each device.
    unsafe { IOObjectRelease(each) };
    found
}

/// The whole number `name` in `dictionary`, when it is a dictionary and holds one.
fn number(dictionary: &Owned, name: &Owned) -> Option<i64> {
    let mut value = 0i64;
    // SAFETY: both objects are live. What is found belongs to the dictionary, which outlives
    // its use, and is read as a number only once it is known to be one; `value` is valid for
    // the 64 bits written.
    unsafe {
        if CFGetTypeID(dictionary.0) != CFDictionaryGetTypeID() {
            return None;
        }
        let found = CFDictionaryGetValue(dictionary.0, name.0);
        if found.is_null() || CFGetTypeID(found) != CFNumberGetTypeID() {
            return None;
        }
        (CFNumberGetValue(found, SIGNED_64, (&raw mut value).cast()) != 0).then_some(value)
    }
}

/// `proc_bsdinfo` of `<sys/proc_info.h>`: 136 bytes, whose fifth word of 32 bits is the
/// process's parent.
const BSD_WORDS: usize = 17;

fn parent(pid: i32) -> Option<i32> {
    let mut words = [0u64; BSD_WORDS];
    let size = i32::try_from(std::mem::size_of_val(&words)).expect("fits");
    // SAFETY: `words` is valid for writes of `size` bytes, is aligned for the structure's
    // widest field, and outlives the call.
    let written = unsafe { proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, words.as_mut_ptr().cast(), size) };
    (written == size).then(|| halves(words[2])[0] as i32)
}

pub fn processes() -> Processes {
    let mut found = Processes::default();
    for pid in pids() {
        let Some(words) = follow::words(pid) else {
            // One that ended meanwhile is no process; another user's is one that is not told.
            let refused = std::io::Error::last_os_error().kind() == std::io::ErrorKind::PermissionDenied;
            found.unread += usize::from(refused);
            continue;
        };
        let words: [u64; USAGE_WORDS] = words;
        let counts = follow::counts(&words);
        let Some(parent) = parent(pid) else { continue };
        let process = Process {
            parent,
            born: words[10],
            name: follow::name(pid),
            cpu: counts.user + counts.system,
            memory: counts.memory,
        };
        found.each.insert(pid, process);
    }
    found
}

fn pids() -> Vec<i32> {
    // SAFETY: with no buffer it writes nothing, and says how many there are.
    let there = unsafe { proc_listallpids(std::ptr::null_mut(), 0) };
    // Room for those that start meanwhile.
    let mut pids = vec![0i32; usize::try_from(there).unwrap_or(0) + 256];
    let size = i32::try_from(std::mem::size_of_val(pids.as_slice())).expect("fits");
    // SAFETY: `pids` is valid for writes of `size` bytes and outlives the call.
    let written = unsafe { proc_listallpids(pids.as_mut_ptr().cast(), size) };
    pids.truncate(usize::try_from(written).unwrap_or(0));
    pids.retain(|pid| *pid > 0);
    pids
}
