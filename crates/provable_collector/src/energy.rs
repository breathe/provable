//! The energy the processors say they drew: the counters the kernel offers as events
//! (`power`, for the whole package, and `power_core`, for each core, where the processor
//! has them). Reading them needs CAP_PERFMON and nothing more. The files under
//! `/sys/class/powercap` hold the same counts and are root's alone to read.
//!
//! A machine without the counters (a virtual one, a processor that has none) has no energy
//! said of it: time is still measured.

use std::fs::File;
use std::io::Read;
use std::os::fd::FromRawFd;
use std::path::Path;

/// Where the kernel describes its sources of events.
const SOURCES: &str = "/sys/bus/event_source/devices";
/// Where it describes each processor.
const PROCESSORS: &str = "/sys/devices/system/cpu";

/// One counter that is open: what is read from it, and how many microjoules one count is.
struct Counter {
    file: File,
    microjoules: f64,
}

impl Counter {
    fn read(&mut self) -> Option<u64> {
        let mut count = [0u8; 8];
        // A counter is read whole, from its start, each time.
        self.file.read_exact(&mut count).ok()?;
        Some((u64::from_le_bytes(count) as f64 * self.microjoules) as u64)
    }
}

/// The energy counters this machine has, open.
#[derive(Default)]
pub struct Energy {
    /// Each core's, with the core's processors.
    cores: Vec<(Vec<u32>, Counter)>,
    package: Option<Counter>,
}

impl Energy {
    /// Open what there is. What cannot be opened is not there.
    pub fn open() -> Energy {
        let sources = Path::new(SOURCES);
        let cores = source(&sources.join("power_core"), "energy-core")
            .map(|(kind, event, microjoules, processors)| {
                processors
                    .into_iter()
                    .filter_map(|processor| {
                        let file = open(kind, event, processor)?;
                        Some((siblings(processor), Counter { file, microjoules }))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // The package's counter is read on one processor of the package. A machine with
        // more than one package has one for each: nothing is then said for the package,
        // since one count would pass for all.
        let package =
            source(&sources.join("power"), "energy-pkg").and_then(|(kind, event, microjoules, processors)| {
                match processors.as_slice() {
                    [processor] => Some(Counter {
                        file: open(kind, event, *processor)?,
                        microjoules,
                    }),
                    _ => None,
                }
            });
        Energy { cores, package }
    }

    /// Each core's count with the core's processors, and the package's, in microjoules. A
    /// counter that cannot be read is left out.
    pub fn read(&mut self) -> (Vec<(Vec<u32>, u64)>, Option<u64>) {
        let cores = self
            .cores
            .iter_mut()
            .filter_map(|(processors, counter)| Some((processors.clone(), counter.read()?)))
            .collect();
        (cores, self.package.as_mut().and_then(Counter::read))
    }
}

/// A source of events and one event of it: the source's kind, the event's number, how many
/// microjoules a count is, and the processors it is read on.
fn source(folder: &Path, event: &str) -> Option<(u32, u64, f64, Vec<u32>)> {
    let said = |name: &str| std::fs::read_to_string(folder.join(name)).ok();
    let kind = said("type")?.trim().parse().ok()?;
    let number = event_in(&said(&format!("events/{event}"))?)?;
    let joules: f64 = said(&format!("events/{event}.scale"))?.trim().parse().ok()?;
    if said(&format!("events/{event}.unit"))?.trim() != "Joules" {
        return None;
    }
    Some((kind, number, joules * 1e6, list(&said("cpumask")?)))
}

/// The number in what the kernel says of an event: `event=0x02`.
fn event_in(said: &str) -> Option<u64> {
    let number = said.trim().strip_prefix("event=")?;
    match number.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => number.parse().ok(),
    }
}

/// The numbers in a list as the kernel writes one: `0-3,8,10-11`.
fn list(said: &str) -> Vec<u32> {
    let mut numbers = vec![];
    for part in said.trim().split(',').filter(|part| !part.is_empty()) {
        let (first, last) = part.split_once('-').unwrap_or((part, part));
        if let (Ok(first), Ok(last)) = (first.parse::<u32>(), last.parse::<u32>()) {
            numbers.extend(first..=last);
        }
    }
    numbers
}

/// The processors of the core that `processor` is of: itself, where the kernel does not
/// say.
fn siblings(processor: u32) -> Vec<u32> {
    let said = std::fs::read_to_string(format!("{PROCESSORS}/cpu{processor}/topology/thread_siblings_list"));
    match said.map(|said| list(&said)) {
        Ok(found) if !found.is_empty() => found,
        _ => vec![processor],
    }
}

/// Open the counter of the event `event` of the source `kind` on `processor`.
fn open(kind: u32, event: u64, processor: u32) -> Option<File> {
    // What the kernel is told of the event: the first, shortest form of its structure
    // (64 bytes), which every kernel takes. The source's kind, the structure's size, the
    // event; everything else nothing.
    let mut asked = [0u8; 64];
    asked[0..4].copy_from_slice(&kind.to_le_bytes());
    asked[4..8].copy_from_slice(&64u32.to_le_bytes());
    asked[8..16].copy_from_slice(&event.to_le_bytes());
    /// Close the counter when another program is started.
    const CLOSE_ON_EXEC: libc::c_ulong = 8;
    // SAFETY: `asked` is a structure of this function's own, of the size it says. Of no
    // one process (-1), on one processor, in no group (-1).
    let opened = unsafe {
        libc::syscall(
            libc::SYS_perf_event_open,
            asked.as_ptr(),
            -1 as libc::c_int,
            processor as libc::c_int,
            -1 as libc::c_int,
            CLOSE_ON_EXEC,
        )
    };
    if opened < 0 {
        return None;
    }
    // SAFETY: the kernel has just given this descriptor, and nothing else holds it.
    Some(unsafe { File::from_raw_fd(opened as libc::c_int) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernels_lists_and_events_are_read() {
        assert_eq!(list("0-3,8,10-11\n"), [0, 1, 2, 3, 8, 10, 11]);
        assert_eq!(list("0\n"), [0]);
        assert_eq!(list("\n"), [] as [u32; 0]);
        assert_eq!(list("x,2"), [2]);
        assert_eq!(event_in("event=0x02\n"), Some(2));
        assert_eq!(event_in("event=1"), Some(1));
        assert_eq!(event_in("config=1"), None);
    }

    #[test]
    fn a_source_that_is_not_there_is_no_source() {
        assert!(source(Path::new("/nowhere/power"), "energy-pkg").is_none());
    }

    #[test]
    fn a_source_is_read_from_what_the_kernel_says_of_it() {
        let folder = std::env::temp_dir().join(format!("provable-collector-energy-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("events")).unwrap();
        for (name, said) in [
            ("type", "15\n"),
            ("cpumask", "0-1\n"),
            ("events/energy-core", "event=0x01\n"),
            ("events/energy-core.scale", "2.3283064365386962890625e-10\n"),
            ("events/energy-core.unit", "Joules\n"),
        ] {
            std::fs::write(folder.join(name), said).unwrap();
        }
        let (kind, event, microjoules, processors) = source(&folder, "energy-core").unwrap();
        assert_eq!((kind, event, processors), (15, 1, vec![0, 1]));
        assert!((microjoules - 2.328_306_436_538_696e-4).abs() < 1e-12);
        // One that counts in another unit is not read as joules.
        std::fs::write(folder.join("events/energy-core.unit"), "Watts\n").unwrap();
        assert!(source(&folder, "energy-core").is_none());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
