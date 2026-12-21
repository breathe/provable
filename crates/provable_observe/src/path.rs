//! A path, from what a record holds of one.
//!
//! The kernel gives the path of a file that was opened whole. Of an open that failed there
//! is no file to give the path of: there is the name as it was asked for, and the folder
//! it was asked from, which the kernel's programs walk to the process's root. The path
//! written is that folder and the name, put together by the words alone (`clean`): a `.`
//! and an empty part are dropped, and a `..` drops the part before it. It is the file that
//! was asked for. It is the file's own name only when no part of the name asked for is a
//! link, which nothing here can know of a file that is not there.

/// The path a walk is of: its names are from the file up to the root, each with its end
/// after it, so they are put the other way round. The walk of the root itself is empty.
pub fn from_walk(walk: &[u8]) -> Vec<u8> {
    let names: Vec<&[u8]> = walk.split(|byte| *byte == 0).filter(|name| !name.is_empty()).collect();
    let mut path = Vec::with_capacity(walk.len() + 1);
    for name in names.iter().rev() {
        path.push(b'/');
        path.extend(*name);
    }
    if path.is_empty() {
        path.push(b'/');
    }
    path
}

/// `path` from the root with no `.`, no `..` and no empty part: by the words alone, with no
/// look at any disk. A `..` at the root stays at the root, as it does for the kernel.
pub fn clean(path: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = vec![];
    for part in path.split(|byte| *byte == b'/') {
        match part {
            b"" | b"." => {}
            b".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    let mut cleaned = Vec::with_capacity(path.len() + 1);
    for part in parts {
        cleaned.push(b'/');
        cleaned.extend(part);
    }
    if cleaned.is_empty() {
        cleaned.push(b'/');
    }
    cleaned
}

/// The file `name` asks for from the folder `folder`.
pub fn under(folder: &[u8], name: &[u8]) -> Vec<u8> {
    let mut joined = Vec::with_capacity(folder.len() + 1 + name.len());
    joined.extend(folder);
    joined.push(b'/');
    joined.extend(name);
    clean(&joined)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_walk_is_read_from_the_root_down() {
        assert_eq!(from_walk(b"a.txt\0unit\0scratch\0"), b"/scratch/unit/a.txt");
        assert_eq!(from_walk(b"etc\0"), b"/etc");
        assert_eq!(from_walk(b""), b"/");
    }

    #[test]
    fn a_path_is_cleaned_by_its_words() {
        for (given, cleaned) in [
            ("/", "/"),
            ("//", "/"),
            ("/etc/hosts", "/etc/hosts"),
            ("/etc//hosts/", "/etc/hosts"),
            ("/etc/./hosts", "/etc/hosts"),
            ("/etc/ssl/../hosts", "/etc/hosts"),
            ("/../../etc", "/etc"),
            ("/a/b/../..", "/"),
        ] {
            assert_eq!(String::from_utf8(clean(given.as_bytes())).unwrap(), cleaned, "{given}");
        }
    }

    #[test]
    fn a_name_is_asked_for_from_a_folder() {
        assert_eq!(under(b"/scratch/unit", b"rel/name"), b"/scratch/unit/rel/name");
        assert_eq!(under(b"/scratch/unit", b"../other"), b"/scratch/other");
        assert_eq!(under(b"/", b"etc"), b"/etc");
    }

    /// Whatever is cleaned starts at the root, has no part that is empty, `.` or `..`, and
    /// is left as it is by being cleaned again.
    #[test]
    fn what_is_cleaned_is_a_path_from_the_root_and_stays_as_it_is() {
        let parts = ["", ".", "..", "a", "b.c", "..."];
        let mut given = vec![String::new()];
        for _ in 0..4 {
            given = given
                .iter()
                .flat_map(|before| parts.iter().map(move |part| format!("{before}/{part}")))
                .collect();
        }
        for path in given {
            let cleaned = clean(path.as_bytes());
            assert_eq!(cleaned[0], b'/', "{path}");
            if cleaned != b"/" {
                assert!(
                    cleaned[1..]
                        .split(|byte| *byte == b'/')
                        .all(|part| !matches!(part, b"" | b"." | b"..")),
                    "{path}"
                );
            }
            assert_eq!(clean(&cleaned), cleaned, "{path}");
        }
    }
}
