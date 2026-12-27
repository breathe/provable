//! A record as the programs in the kernel send it: `struct collector_record` of `bpf/collector.h`,
//! then a name and a walk. A test holds the numbers here to that header.

pub const FORK: u32 = 1;
pub const EXEC: u32 = 2;
pub const EXIT: u32 = 3;
pub const OPEN: u32 = 4;
pub const OPEN_FAILED: u32 = 5;
pub const LOOK: u32 = 6;
pub const LOOK_FAILED: u32 = 7;
/// Asked for by a name, and how that came out was not seen.
pub const OPEN_UNSEEN: u32 = 8;
pub const LOOK_UNSEEN: u32 = 9;
/// Opened by no name.
pub const OPEN_UNNAMED: u32 = 10;

/// The path is whole: the kernel's own, or a walk that arrived at the process's root.
pub const WHOLE: u32 = 1;
/// The file is among another's mounts: its path is its name there.
pub const ELSEWHERE: u32 = 2;

/// The bytes of the record before its name and walk: one word of 8 and eight of 4.
pub const HEAD: usize = 40;
/// The most trees watched at once. A set of watches is a word with the bit of each one's
/// number.
pub const WATCHES: u32 = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record<'a> {
    /// When, by the kernel's clock that does not go back, in nanoseconds.
    pub ktime_ns: u64,
    pub kind: u32,
    /// The process, not the thread.
    pub pid: u32,
    /// For a fork the process that made it; for an open the flags of the open.
    pub other: u32,
    /// For an open that failed, the error, negative.
    pub result: i32,
    pub flags: u32,
    /// The set of watches the process is of.
    pub watches: u32,
    /// A name or a path, without its end.
    pub name: &'a [u8],
    /// Names from a file up to the root, each with its end after it.
    pub walk: &'a [u8],
}

impl Record<'_> {
    pub fn whole(&self) -> bool {
        self.flags & WHOLE != 0
    }

    pub fn elsewhere(&self) -> bool {
        self.flags & ELSEWHERE != 0
    }
}

/// The record in `bytes`, or none when they are not one.
pub fn read(bytes: &[u8]) -> Option<Record<'_>> {
    let word = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let name_bytes = word(28)? as usize;
    let walk_bytes = word(32)? as usize;
    let name_ends = HEAD.checked_add(name_bytes)?;
    let name = bytes.get(HEAD..name_ends)?;
    let walk = bytes.get(name_ends..name_ends.checked_add(walk_bytes)?)?;
    Some(Record {
        ktime_ns: u64::from_le_bytes(bytes.get(0..8)?.try_into().ok()?),
        kind: word(8)?,
        pid: word(12)?,
        other: word(16)?,
        result: word(20)? as i32,
        flags: word(24)?,
        watches: word(36)?,
        name: name.split(|byte| *byte == 0).next().unwrap_or_default(),
        walk,
    })
}

/// The set of watches the record in `bytes` is of, or none when they are too short to say.
pub fn watches(bytes: &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(HEAD - 4..HEAD)?.try_into().ok()?))
}

/// Whether the record in `bytes` is of a process that began, ran a program or ended, and not
/// of a file.
pub fn of_a_process(bytes: &[u8]) -> bool {
    let kind = bytes.get(8..12).and_then(|kind| kind.try_into().ok());
    kind.is_some_and(|kind| matches!(u32::from_le_bytes(kind), FORK | EXEC | EXIT))
}

/// The bytes of a record, as the kernel would send it: for tests, and for a source of
/// records that is not the kernel.
pub fn write(record: &Record<'_>) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(HEAD + record.name.len() + 1 + record.walk.len());
    let name_bytes = if record.name.is_empty() {
        0
    } else {
        record.name.len() + 1
    };
    bytes.extend(record.ktime_ns.to_le_bytes());
    for word in [record.kind, record.pid, record.other] {
        bytes.extend(word.to_le_bytes());
    }
    bytes.extend(record.result.to_le_bytes());
    bytes.extend(record.flags.to_le_bytes());
    bytes.extend(u32::try_from(name_bytes).unwrap_or(0).to_le_bytes());
    bytes.extend(u32::try_from(record.walk.len()).unwrap_or(0).to_le_bytes());
    bytes.extend(record.watches.to_le_bytes());
    if name_bytes > 0 {
        bytes.extend(record.name);
        bytes.push(0);
    }
    bytes.extend(record.walk);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The number a name is given in the header the kernel's programs are compiled with.
    fn defined(name: &str) -> i64 {
        include_str!("../../provable_collector/bpf/collector.h")
            .lines()
            .find_map(|line| {
                let mut words = line.split_whitespace();
                (words.next() == Some("#define") && words.next() == Some(name))
                    .then(|| words.next().and_then(|number| number.parse().ok()))
                    .flatten()
            })
            .unwrap_or_else(|| panic!("bpf/collector.h defines no {name}"))
    }

    #[test]
    fn the_numbers_here_are_the_headers() {
        for (name, here) in [
            ("COLLECTOR_FORK", FORK),
            ("COLLECTOR_EXEC", EXEC),
            ("COLLECTOR_EXIT", EXIT),
            ("COLLECTOR_OPEN", OPEN),
            ("COLLECTOR_OPEN_FAILED", OPEN_FAILED),
            ("COLLECTOR_LOOK", LOOK),
            ("COLLECTOR_LOOK_FAILED", LOOK_FAILED),
            ("COLLECTOR_OPEN_UNSEEN", OPEN_UNSEEN),
            ("COLLECTOR_LOOK_UNSEEN", LOOK_UNSEEN),
            ("COLLECTOR_OPEN_UNNAMED", OPEN_UNNAMED),
            ("COLLECTOR_WHOLE", WHOLE),
            ("COLLECTOR_ELSEWHERE", ELSEWHERE),
            ("COLLECTOR_WATCHES", WATCHES),
            ("COLLECTOR_BUSY_PLACES", WATCHES + 1),
        ] {
            assert_eq!(defined(name), i64::from(here), "{name}");
        }
        // The record's fields, in the header's order, are one word of 8 bytes and then
        // words of 4: their sum is where the name starts.
        let header = include_str!("../../provable_collector/bpf/collector.h");
        let fields = header
            .split("struct collector_record {")
            .nth(1)
            .unwrap()
            .split('}')
            .next()
            .unwrap();
        let bytes: usize = fields
            .lines()
            .filter_map(|line| match line.split_whitespace().next() {
                Some("__u64") => Some(8),
                Some("__u32" | "__s32") => Some(4),
                _ => None,
            })
            .sum();
        assert_eq!(bytes, HEAD);
    }

    #[test]
    fn a_record_written_is_the_record_read() {
        let record = Record {
            ktime_ns: 7_000_000_123,
            kind: OPEN_FAILED,
            pid: 41,
            other: 2,
            result: -2,
            flags: WHOLE,
            watches: 0b101,
            name: b"rel/name",
            walk: b"unit\0scratch\0",
        };
        assert_eq!(read(&write(&record)), Some(record));
    }

    #[test]
    fn bytes_that_are_no_record_are_none() {
        let whole = write(&Record {
            ktime_ns: 1,
            kind: OPEN,
            pid: 1,
            other: 0,
            result: 0,
            flags: 0,
            watches: 1,
            name: b"/etc/hosts",
            walk: b"",
        });
        for cut in 0..whole.len() {
            assert_eq!(read(&whole[..cut]), None, "{cut} bytes");
        }
        let mut lying = whole.clone();
        lying[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(read(&lying), None);
    }
}
