//! What the tree uses: how long its processes ran on the machine's processors, how much of
//! the energy the processors drew is the tree's, and how many bytes it had from other
//! machines and gave them.
//!
//! A collector has the kernel count time and bytes and the processor count energy. All are
//! totals. This takes them every so often and writes what was added since the last time.
//!
//! Bytes are measured, by process: what a program gave a socket or took from one, without
//! what went over the machine's own loopback.
//!
//! Time is measured: each moment a task of the tree held a processor. Energy is not: a
//! processor says how much it drew, never for whom. The tree's part is reckoned from its
//! part of the time, and the line says the whole beside it, so the reckoning can be
//! judged:
//! - where each core counts its own energy, a core's is divided by who ran on that core:
//!   the tree's part of the time anything ran there;
//! - where only the whole package counts, the package's is divided by the tree's part of
//!   the time anything ran on any processor.
//!
//! What a core draws while nothing runs on it is nobody's and is given to nobody. What the
//! package draws outside its cores (memory, graphics) is in the package's count and in no
//! core's, so it is never given to the tree where cores are counted.

use crate::line;
use std::collections::BTreeMap;

/// The counters at one moment. Each is a total: since the watch began for time, and since
/// some moment before it for energy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Each process of the tree that has run.
    pub ran: Vec<Ran>,
    /// For each processor, by its number: how long anything ran on it, and how long the
    /// tree did, in nanoseconds.
    pub busy: Vec<[u64; 2]>,
    /// Each core that counts its energy: its processors, and microjoules.
    pub cores: Vec<(Vec<u32>, u64)>,
    /// The package's energy, in microjoules, where it is counted.
    pub package: Option<u64>,
    /// Whether what is sent and received is counted: when not, `ran` says none of it.
    pub network: bool,
}

/// How long one process of the tree has run, and what it sent and received.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ran {
    pub process: u32,
    /// When it was first seen to run, by the kernel's clock: a number given to another
    /// process later is told from this one by it.
    pub born_ns: u64,
    /// How long, in nanoseconds.
    pub ns: u64,
    /// The bytes it had from other machines, and gave them.
    pub received: u64,
    pub sent: u64,
}

/// How the tree's energy is reckoned, as the first line says it.
pub const BY_CORES: &str = "cores";
pub const BY_PACKAGE: &str = "package";
pub const BY_NOTHING: &str = "none";

impl Counts {
    /// How the tree's energy is reckoned from these.
    pub fn energy_by(&self) -> &'static str {
        if !self.cores.is_empty() {
            BY_CORES
        } else if self.package.is_some() {
            BY_PACKAGE
        } else {
            BY_NOTHING
        }
    }
}

/// What was used between two takings of the counters.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Used {
    /// How long the tree ran, over every processor, in microseconds.
    pub cpu_us: u64,
    /// How long anything ran, over every processor, in microseconds.
    pub machine_cpu_us: u64,
    /// The tree's part of the energy, in microjoules, where energy is counted.
    pub energy_uj: Option<u64>,
    /// What the cores drew, where they are counted.
    pub cores_uj: Option<u64>,
    /// What the package drew, where it is counted.
    pub package_uj: Option<u64>,
    /// Each process that ran, with how long, in microseconds.
    pub pids: Vec<(u32, u64)>,
    /// Each process that had bytes from another machine or gave it some: how many it
    /// received, and sent.
    pub network: Vec<(u32, u64, u64)>,
}

/// `part` of `whole`, of `amount`. Nothing of nothing.
fn share(amount: u64, part: u64, whole: u64) -> u64 {
    if whole == 0 {
        return 0;
    }
    (u128::from(amount) * u128::from(part.min(whole)) / u128::from(whole)) as u64
}

/// What was used from `before` to `now`.
pub fn used(before: &Counts, now: &Counts) -> Used {
    // A count is never lower than it was but for a moment: what is read of a task as it
    // leaves a processor may be read a little short, and is made up the next time.
    let added = |before: u64, now: u64| now.saturating_sub(before);
    let busy: Vec<[u64; 2]> = now
        .busy
        .iter()
        .enumerate()
        .map(|(processor, now)| {
            let before = before.busy.get(processor).copied().unwrap_or_default();
            [added(before[0], now[0]), added(before[1], now[1])]
        })
        .collect();
    let over = |processors: &mut dyn Iterator<Item = usize>| {
        processors
            .filter_map(|processor| busy.get(processor))
            .fold([0u64; 2], |sum, each| [sum[0] + each[0], sum[1] + each[1]])
    };
    let [all_ns, tree_ns] = over(&mut (0..busy.len()));
    // A process is the same one as before when its number and its first moment are.
    let was: BTreeMap<(u32, u64), &Ran> = before.ran.iter().map(|ran| ((ran.process, ran.born_ns), ran)).collect();
    let mut pids: BTreeMap<u32, u64> = BTreeMap::new();
    let mut network: BTreeMap<u32, (u64, u64)> = BTreeMap::new();
    for ran in &now.ran {
        let nothing = Ran::default();
        let before = was.get(&(ran.process, ran.born_ns)).copied().unwrap_or(&nothing);
        *pids.entry(ran.process).or_default() += added(before.ns, ran.ns) / 1000;
        let (received, sent) = network.entry(ran.process).or_default();
        *received += added(before.received, ran.received);
        *sent += added(before.sent, ran.sent);
    }
    let pids: Vec<(u32, u64)> = pids.into_iter().filter(|(_, ran)| *ran > 0).collect();
    let network = network
        .into_iter()
        .filter(|(_, (received, sent))| received + sent > 0)
        .map(|(process, (received, sent))| (process, received, sent))
        .collect();
    let core_was: BTreeMap<&[u32], u64> = before
        .cores
        .iter()
        .map(|(processors, energy)| (processors.as_slice(), *energy))
        .collect();
    let cores: Vec<(&[u32], u64)> = now
        .cores
        .iter()
        .filter_map(|(processors, energy)| {
            let was = core_was.get(processors.as_slice())?;
            Some((processors.as_slice(), added(*was, *energy)))
        })
        .collect();
    let package_uj = match (before.package, now.package) {
        (Some(before), Some(now)) => Some(added(before, now)),
        _ => None,
    };
    let (energy_uj, cores_uj) = if cores.is_empty() {
        (package_uj.map(|package| share(package, tree_ns, all_ns)), None)
    } else {
        let tree: u64 = cores
            .iter()
            .map(|(processors, energy)| {
                let [all, tree] = over(&mut processors.iter().map(|processor| *processor as usize));
                share(*energy, tree, all)
            })
            .sum();
        (Some(tree), Some(cores.iter().map(|(_, energy)| energy).sum()))
    };
    Used {
        cpu_us: tree_ns / 1000,
        machine_cpu_us: all_ns / 1000,
        energy_uj,
        cores_uj,
        package_uj,
        pids,
        network,
    }
}

/// The counters as they were last taken, and when.
pub struct Usage {
    before: Counts,
    at_ms: i64,
}

impl Usage {
    /// Begin from `counts`, taken at `at_ms`.
    pub fn begin(counts: Counts, at_ms: i64) -> Usage {
        Usage { before: counts, at_ms }
    }

    /// When the counters were last taken.
    pub fn at_ms(&self) -> i64 {
        self.at_ms
    }

    /// Take `counts` at `at_ms` and write what the tree used since the last taking. A
    /// stretch in which the tree did not run has no line, since nothing is its, unless the
    /// count was `asked` for: whoever asked waits for the answer.
    pub fn take(&mut self, out: &mut Vec<u8>, counts: Counts, at_ms: i64, asked: bool) {
        let used = used(&self.before, &counts);
        if asked || used.cpu_us > 0 || !used.pids.is_empty() || !used.network.is_empty() {
            line::usage(out, at_ms, at_ms - self.at_ms, &used);
        }
        self.before = counts;
        self.at_ms = at_ms;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counts(ran: &[(u32, u64)], busy: &[[u64; 2]]) -> Counts {
        Counts {
            ran: ran
                .iter()
                .map(|(process, ns)| Ran {
                    process: *process,
                    born_ns: 1,
                    ns: *ns,
                    ..Ran::default()
                })
                .collect(),
            busy: busy.to_vec(),
            ..Counts::default()
        }
    }

    #[test]
    fn time_is_what_was_added_for_the_tree_and_for_the_machine() {
        let before = counts(&[(7, 1_000_000)], &[[5_000_000, 1_000_000], [0, 0]]);
        let now = counts(
            &[(7, 4_000_000), (8, 2_000_000), (9, 0)],
            &[[9_000_000, 4_000_000], [6_000_000, 2_000_000]],
        );
        let used = used(&before, &now);
        assert_eq!(used.cpu_us, 5_000);
        assert_eq!(used.machine_cpu_us, 10_000);
        // A process that did not run is not listed.
        assert_eq!(used.pids, [(7, 3_000), (8, 2_000)]);
        assert_eq!((used.energy_uj, used.cores_uj, used.package_uj), (None, None, None));
    }

    #[test]
    fn a_number_given_to_a_new_process_starts_from_nothing() {
        let before = counts(&[(7, 9_000_000)], &[[9_000_000, 9_000_000]]);
        let mut now = counts(&[(7, 2_000_000)], &[[11_000_000, 11_000_000]]);
        now.ran[0].born_ns = 50;
        assert_eq!(used(&before, &now).pids, [(7, 2_000)]);
    }

    /// Bytes are what each process added since the last taking, and a process that added
    /// none is not listed. A number given to a new process brings none of the old one's.
    #[test]
    fn bytes_are_what_each_process_added() {
        let moved = |process, born_ns, received, sent| Ran {
            process,
            born_ns,
            ns: 0,
            received,
            sent,
        };
        let before = Counts {
            ran: vec![moved(7, 1, 1_000, 10), moved(8, 1, 500, 500), moved(9, 1, 70, 7)],
            ..Counts::default()
        };
        let now = Counts {
            ran: vec![moved(7, 1, 4_000, 10), moved(8, 1, 500, 500), moved(9, 2, 5, 6)],
            ..Counts::default()
        };
        assert_eq!(used(&before, &now).network, [(7, 3_000, 0), (9, 5, 6)]);
        // It is said though none of them ran for as much as a microsecond.
        let mut out = vec![];
        Usage::begin(before, 1_000).take(&mut out, now, 2_000, false);
        let said: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(said["network"], serde_json::json!([[7, 3_000, 0], [9, 5, 6]]));
    }

    #[test]
    fn a_count_read_a_little_short_is_nothing_added_and_is_made_up_after() {
        let before = counts(&[(7, 9_000_000)], &[[9_000_000, 9_000_000]]);
        let short = counts(&[(7, 8_000_000)], &[[8_000_000, 8_000_000]]);
        let said = used(&before, &short);
        assert_eq!((said.cpu_us, said.machine_cpu_us, said.pids), (0, 0, vec![]));
    }

    #[test]
    fn a_cores_energy_is_divided_by_who_ran_on_it() {
        let mut before = counts(&[], &[[0, 0]; 4]);
        before.cores = vec![(vec![0, 2], 100), (vec![1, 3], 100)];
        before.package = Some(1_000);
        // The first core: the tree ran 3 of the 4 ms anything ran on its two processors.
        // The second: something else ran, and the tree did not.
        let mut now = counts(
            &[(7, 3_000_000)],
            &[[2_000_000, 1_000_000], [8_000_000, 0], [2_000_000, 2_000_000], [0, 0]],
        );
        now.cores = vec![(vec![0, 2], 900), (vec![1, 3], 500)];
        now.package = Some(3_000);
        let used = used(&before, &now);
        assert_eq!(used.energy_uj, Some(600));
        assert_eq!(used.cores_uj, Some(1_200));
        assert_eq!(used.package_uj, Some(2_000));
        assert_eq!(now.energy_by(), BY_CORES);
    }

    #[test]
    fn a_core_on_which_nothing_ran_gives_the_tree_nothing() {
        let mut before = counts(&[], &[[0, 0]]);
        before.cores = vec![(vec![0], 0)];
        let mut now = counts(&[], &[[0, 0]]);
        now.cores = vec![(vec![0], 700)];
        let used = used(&before, &now);
        assert_eq!((used.energy_uj, used.cores_uj), (Some(0), Some(700)));
    }

    #[test]
    fn with_only_the_package_counted_it_is_divided_by_the_trees_part_of_all_time() {
        let mut before = counts(&[], &[[0, 0], [0, 0]]);
        before.package = Some(500);
        let mut now = counts(&[(7, 1_000_000)], &[[1_000_000, 1_000_000], [3_000_000, 0]]);
        now.package = Some(4_500);
        let used = used(&before, &now);
        assert_eq!(
            (used.energy_uj, used.cores_uj, used.package_uj),
            (Some(1_000), None, Some(4_000))
        );
        assert_eq!(now.energy_by(), BY_PACKAGE);
        assert_eq!(counts(&[], &[]).energy_by(), BY_NOTHING);
    }

    #[test]
    fn a_stretch_in_which_the_tree_did_not_run_has_no_line() {
        let mut usage = Usage::begin(counts(&[], &[[0, 0]]), 1_000);
        let mut out = vec![];
        usage.take(&mut out, counts(&[], &[[5_000_000, 0]]), 2_000, false);
        assert!(out.is_empty());
        usage.take(
            &mut out,
            counts(&[(7, 2_000_000)], &[[9_000_000, 2_000_000]]),
            3_500,
            false,
        );
        let said: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(
            said,
            serde_json::json!({"kind": "usage", "at_ms": 3_500, "over_ms": 1_500, "cpu_us": 2_000,
                "machine_cpu_us": 4_000, "pids": [[7, 2_000]]})
        );
        // One that was asked for is said all the same.
        out.clear();
        let still = usage.before.clone();
        usage.take(&mut out, still, 3_600, true);
        let said: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!((&said["cpu_us"], &said["at_ms"]), (&0.into(), &3_600.into()));
    }
}
