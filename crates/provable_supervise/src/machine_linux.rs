//! What Linux says of the whole machine, in `/proc` and `/sys`.

use super::{Memory, Process, Processes, Totals};
use crate::follow::{TICKS, field, fields};
use std::fs;

fn text(path: &str) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

pub fn totals() -> Totals {
    let stat = text("/proc/stat");
    let (busy, all) = processors(&stat);
    Totals {
        busy,
        all,
        // The first line is of all of them, and each has its own after it.
        processors: stat
            .lines()
            .filter(|line| line.starts_with("cpu"))
            .count()
            .saturating_sub(1),
        memory: memory(
            &text("/proc/meminfo"),
            &text("/proc/vmstat"),
            &text("/proc/pressure/memory"),
        ),
        disk: disks(),
        gpu: gpu(),
    }
}

/// The time every processor worked, and all of it, from the first line of `/proc/stat`.
/// Waiting for a disk is idle, and time a virtual machine did not get is no time at all.
fn processors(stat: &str) -> (f64, f64) {
    let ticks: Vec<u64> = stat
        .lines()
        .next()
        .unwrap_or_default()
        .split_whitespace()
        .skip(1)
        // What guests ran, the 9th and 10th, is in the first two already.
        .take(8)
        .filter_map(|ticks| ticks.parse().ok())
        .collect();
    let at = |place: usize| ticks.get(place).copied().unwrap_or(0) as f64 / TICKS;
    let (idle, stolen) = (at(3) + at(4), at(7));
    let all = ticks.iter().sum::<u64>() as f64 / TICKS;
    (all - idle - stolen, all)
}

fn memory(meminfo: &str, vmstat: &str, pressure: &str) -> Option<Memory> {
    let bytes = |name| field(meminfo, name).map(|kilobytes| kilobytes * 1024);
    let total = bytes("MemTotal")?;
    let pages = |name: &str| {
        vmstat
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(' ')?.trim().parse::<u64>().ok())
            .unwrap_or(0)
            * rustix::param::page_size() as u64
    };
    Some(Memory {
        total,
        used: total.saturating_sub(bytes("MemAvailable")?),
        returned: pages("pswpin"),
        moved_out: pages("pswpout"),
        waited: pressure
            .lines()
            .find(|line| line.starts_with("some "))
            .and_then(|line| line.rsplit_once("total=")?.1.trim().parse::<u64>().ok())
            .map(|microseconds| microseconds as f64 / 1e6),
    })
}

/// What was read from and written to the machine's disks: whole ones, and not the devices
/// that lie on others, whose traffic would be counted twice.
fn disks() -> Option<(u64, u64)> {
    let whole = fs::read_dir("/sys/block").ok()?.flatten().filter(|disk| {
        // One that lies on no other names a device of the machine's.
        disk.path().join("device").exists()
    });
    let mut all = None;
    for disk in whole {
        // Sectors, of 512 bytes whatever the disk's own are, are the 3rd field and the 7th.
        let stat = text(&disk.path().join("stat").display().to_string());
        let sectors: Vec<u64> = stat.split_whitespace().filter_map(|count| count.parse().ok()).collect();
        if let (Some(read), Some(written)) = (sectors.get(2), sectors.get(6)) {
            let (reads, writes) = all.get_or_insert((0, 0));
            *reads += read * 512;
            *writes += written * 512;
        }
    }
    all
}

/// How busy the busiest graphics processor is, where its driver says it to any user.
fn gpu() -> Option<f64> {
    fs::read_dir("/sys/class/drm")
        .ok()?
        .flatten()
        .filter_map(|card| fs::read_to_string(card.path().join("device/gpu_busy_percent")).ok())
        .filter_map(|percent| percent.trim().parse::<f64>().ok())
        .map(|percent| (percent / 100.0).clamp(0.0, 1.0))
        .reduce(f64::max)
}

pub fn processes() -> Processes {
    let mut found = Processes::default();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|name| name.parse::<i32>().ok()) else {
            continue;
        };
        match fs::read_to_string(entry.path().join("stat")) {
            Ok(stat) => found.each.extend(process(&stat).map(|process| (pid, process))),
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => found.unread += 1,
            // It ended meanwhile.
            Err(_) => {}
        }
    }
    found
}

/// The process of a `stat` line.
fn process(stat: &str) -> Option<Process> {
    let fields = fields(stat)?;
    let at = |place: usize| fields.get(place)?.parse::<u64>().ok();
    let parent = fields.get(1)?.parse().ok()?;
    let name = &stat[stat.find('(')? + 1..stat.rfind(')')?];
    Some(Process {
        parent,
        born: at(19)?,
        // The kernel's own threads, which descend from the second process, are named for
        // the work each has at the moment after a `/`.
        name: match parent {
            2 => name.split('/').next()?,
            _ => name,
        }
        .to_owned(),
        cpu: (at(11)? + at(12)?) as f64 / TICKS,
        memory: at(21)? * rustix::param::page_size() as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_nothing_ran_is_not_busy() {
        let (busy, all) = processors("cpu  100 0 50 800 50 10 20 70 30 0\ncpu0 1 1 1 1\n");
        assert_eq!((busy, all), (1.8, 11.0));
        assert_eq!(processors(""), (0.0, 0.0));
    }

    #[test]
    fn a_process_is_read_past_any_name() {
        let line = "42 (a b) 1 (c)) S 7 42 42 0 -1 4194304 9 8 7 6 150 25 300 50 20 0 1 0 5555 0 3 0";
        let seen = process(line).unwrap();
        assert_eq!((seen.name.as_str(), seen.parent, seen.born), ("a b) 1 (c)", 7, 5555));
        assert_eq!(seen.cpu, 1.75);
        assert_eq!(seen.memory, 3 * rustix::param::page_size() as u64);
        let thread = "9 (kworker/3:1-events) I 2 0 0 0 -1 0 0 0 0 0 1 1 0 0 20 0 1 0 5 0 0 0";
        assert_eq!(process(thread).unwrap().name, "kworker");
        assert_eq!(process("42 (cut"), None);
    }

    #[test]
    fn memory_is_what_is_not_available() {
        let seen = memory(
            "MemTotal: 1000 kB\nMemFree: 10 kB\nMemAvailable: 400 kB\n",
            "pswpin 2\npswpout 3\n",
            "some avg10=0.00 avg60=0.00 avg300=0.00 total=1500000\nfull avg10=0.00 total=9\n",
        )
        .unwrap();
        assert_eq!((seen.total, seen.used), (1_024_000, 614_400));
        assert_eq!(seen.moved_out, 3 * rustix::param::page_size() as u64);
        assert_eq!(seen.waited, Some(1.5));
        // A kernel that does not count waiting says none.
        assert_eq!(
            memory("MemTotal: 9 kB\nMemAvailable: 4 kB\n", "", "").unwrap().waited,
            None
        );
    }
}
