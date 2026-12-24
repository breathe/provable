use crate::cache::{CacheConfig, Slot, Synced, evict, held, sync_tree};
use crate::confine::{GIVEN, SHOWN, SHOWN_ON_MACOS, SHOWN_WITH_GPU, SHOWN_WITH_NETWORK, gpus, namespaces, profile};
use std::fs::{self, File};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

/// Syncing a kept tree writes only what differs, keeps the times of what does not, removes
/// what the inputs no longer hold, and puts back what a command changed in it.
#[test]
fn a_kept_tree_is_synced_by_writing_only_what_differs() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two, tree) = (dir.path().join("one"), dir.path().join("two"), dir.path().join("tree"));
    for (root, b) in [(&one, "b"), (&two, "B")] {
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("a.rs"), "a").unwrap();
        fs::write(root.join("sub/b.rs"), b).unwrap();
    }
    // Dated 1970 and read-only, as in the store.
    let epoch = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1);
    for path in ["one/a.rs", "one/sub/b.rs", "two/a.rs", "two/sub/b.rs"] {
        let path = dir.path().join(path);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(epoch)
            .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
    }
    fs::write(one.join("gone.rs"), "x").unwrap();
    std::os::unix::fs::symlink("a.rs", two.join("link")).unwrap();

    let modified = |path: &Path| fs::metadata(path).unwrap().modified().unwrap();
    let first = sync_tree(&one, &tree).unwrap();
    assert_eq!(first.written, 3);
    let a_time = modified(&tree.join("a.rs"));
    std::thread::sleep(std::time::Duration::from_millis(20));
    // A command wrote into the tree; the next sync takes it out.
    fs::write(tree.join("sub/built.o"), "o").unwrap();
    fs::write(tree.join("a.rs"), "edited").unwrap();

    let before_second = std::time::SystemTime::now();
    let second = sync_tree(&two, &tree).unwrap();
    assert_eq!(
        second,
        Synced {
            kept: 0,
            written: 3,
            removed: 2
        },
        "a.rs and b.rs rewritten, the link added; gone.rs and built.o removed"
    );
    let third = sync_tree(&two, &tree).unwrap();
    assert_eq!(third.written + third.removed, 0, "{third:?}");
    assert!(modified(&tree.join("a.rs")) > a_time);
    let b_time = modified(&tree.join("sub/b.rs"));
    assert!(
        b_time >= before_second,
        "a rewritten file is dated now, not as its source"
    );
    sync_tree(&two, &tree).unwrap();
    assert_eq!(
        modified(&tree.join("sub/b.rs")),
        b_time,
        "an unchanged file keeps its time"
    );
    assert_eq!(fs::read_to_string(tree.join("a.rs")).unwrap(), "a");
    assert!(!tree.join("gone.rs").exists() && !tree.join("sub/built.o").exists());
    assert_eq!(fs::read_link(tree.join("link")).unwrap(), Path::new("a.rs"));
    // Writable by its owner, so a command may write and the next sync may replace.
    assert_eq!(
        fs::metadata(tree.join("a.rs")).unwrap().permissions().mode() & 0o777,
        0o644
    );
}

/// A step measures its own slot and reads what every other says of itself: the size written
/// when a slot's last use ended stands until its next use, is what it held before for as
/// long as that use goes on, and is measured again once when that use ended without
/// measuring it, as a killed run's does. A slot's limit goes by the same size.
#[test]
fn a_slot_says_its_own_size_and_no_other_step_walks_it() {
    let root = tempfile::tempdir().unwrap();
    let checkout = tempfile::tempdir().unwrap();
    let config = CacheConfig {
        root: root.path().into(),
        budget: Some(1 << 30),
        slot_limit: 1 << 20,
    };
    let open = |name: &str| Slot::open(&config, name, None, checkout.path()).unwrap();
    let write = |slot: &Slot, name: &str, bytes: usize| {
        fs::write(slot.dir.join("cache").join(name), vec![0u8; bytes]).unwrap();
    };

    let slot = open("unit");
    write(&slot, "a", 10_000);
    let first = slot.measure().unwrap();
    assert!((10_000..11_000).contains(&first), "{first}");
    drop(slot);
    assert_eq!(held(&config), first);

    // What appears in the folder outside any use is not seen: nobody walked it.
    let dir = Slot::folder(&config, "unit", None, checkout.path());
    fs::write(dir.join("cache/unseen"), vec![0u8; 50_000]).unwrap();
    assert_eq!(held(&config), first);

    // In use, it counts as it was before.
    let slot = open("unit");
    write(&slot, "b", 100_000);
    assert_eq!(held(&config), first);
    // That use ends without measuring it: the next to ask does, and only that one.
    drop(slot);
    let second = held(&config);
    assert!((160_000..161_000).contains(&second), "{second}");
    fs::write(dir.join("cache/unseen"), vec![0u8; 90_000]).unwrap();
    assert_eq!(held(&config), second);

    // A use that grew it past its limit and was killed: the next one empties it.
    let slot = open("unit");
    assert_eq!(slot.reset, None);
    write(&slot, "c", 2 << 20);
    drop(slot);
    let slot = open("unit");
    assert!(slot.reset.is_some_and(|bytes| bytes > 2 << 20), "{:?}", slot.reset);
    // Killed again at once: it is not taken to hold what it held before it was emptied.
    drop(slot);
    assert!(held(&config) < 1_000);

    // The budget frees what the slot says it holds.
    let slot = open("unit");
    write(&slot, "d", 20_000);
    let last = slot.measure().unwrap();
    drop(slot);
    let own = open("other");
    let tight = CacheConfig {
        budget: Some(1),
        ..config.clone()
    };
    let evicted = evict(&tight, &own.dir, 0).unwrap();
    assert_eq!(evicted.len(), 1, "{evicted:?}");
    assert_eq!((evicted[0].bytes, evicted[0].reason), (last, "budget"));
    assert!(!dir.exists() && own.dir.exists());
}

/// The profile allows writes under the given folders and a few devices, denies the rest,
/// and denies signals to processes outside the sandbox. Asked to cut the network, it
/// denies that too, operation by operation, but for loopback, the check's own folders and
/// the sockets it is told to keep. And it answers "no such file" for all of the machine
/// but what it is told to show and the check's own folders.
#[test]
fn the_sandbox_profile_names_only_the_checks_folders() {
    let folders = [PathBuf::from("/scratch/a \"b\""), PathBuf::from("/slot")];
    let shown = [PathBuf::from("/home/someone/store")];
    let whole = profile(&folders, &shown, None);
    assert!(whole.starts_with("(version 1)\n(allow default)\n(deny file-write*)\n"));
    assert!(whole.contains(r#"(subpath "/scratch/a \"b\"") (subpath "/slot") (literal "/dev/null")"#));
    assert!(!whole.contains("network"));
    // The folders on the way are passed through, not listed, and so are the system's links.
    let reads = "(deny file-read* process-exec* (with errno ENOENT) (subpath \"/\"))\n\
         (allow file-read* process-exec* (literal \"/\") (subpath \"/scratch/a \\\"b\\\"\") (subpath \"/slot\") \
         (subpath \"/home/someone/store\"))\n\
         (allow file-read-metadata (literal \"/\") (literal \"/etc\") (literal \"/home\") (literal \"/home/someone\") \
         (literal \"/private/etc/resolv.conf\") (literal \"/scratch\") (literal \"/tmp\") (literal \"/var\"))\n";
    let base = whole.strip_suffix(reads).unwrap_or_else(|| panic!("{whole}"));
    assert!(base.ends_with("(deny signal)\n(allow signal (target self) (target same-sandbox))\n"));
    // Nothing named holds more than its name says: not people's folders, the machine's
    // settings, or what is whoever's puts something there.
    for wide in [
        "/",
        "/Library",
        "/Users",
        "/private",
        "/private/etc",
        "/private/var",
        "/usr",
        "/nix",
    ] {
        assert!(!SHOWN_ON_MACOS.contains(&wide), "{wide}");
    }

    let cut = profile(&folders, &shown, Some(&[PathBuf::from("/run/daemon.socket")]));
    let cut = cut.strip_suffix(reads).unwrap();
    assert!(cut.starts_with(base));
    assert_eq!(
        &cut[base.len()..],
        "(deny network*)\n(allow network-bind (local ip \"*:*\"))\n\
         (allow network-inbound (local ip \"localhost:*\"))\n\
         (allow network-outbound (remote ip \"localhost:*\"))\n\
         (allow network-bind network-inbound network-outbound (subpath \"/scratch/a \\\"b\\\"\") (subpath \"/slot\"))\n\
         (allow network-outbound (literal \"/run/daemon.socket\"))\n"
    );
    // No rule gives the whole network to a local address: an outbound connection's local
    // end is unbound, and such a rule lets every one through.
    assert!(!cut.contains("(allow network* "));
}

/// What a check is started behind on Linux: what is named of the machine, read-only, and
/// nothing else of it, with the files it is given in place of the machine's; one user and
/// one name; a `/dev` and a `/proc` of its own, each of its folders to write, a
/// process namespace, and, with its
/// network cut, a network namespace; then the command, after `--`.
#[test]
fn the_namespaces_of_a_check_hold_only_its_folders_to_write() {
    let folders = [PathBuf::from("/scratch/run"), PathBuf::from("/slot")];
    let store = [PathBuf::from("/elsewhere/store")];
    let given = Some(Path::new("/given"));
    let start = namespaces("/store/bin/bwrap", &folders, true, false, &store, given);
    let named = |paths: &[&str]| -> Vec<String> {
        let each = paths.iter().flat_map(|path| ["--ro-bind-try", path, path]);
        each.map(str::to_owned).collect()
    };
    let mut expected = vec!["/store/bin/bwrap", "--die-with-parent", "--unshare-pid"];
    expected.extend(["--unshare-user", "--uid", "1000", "--gid", "100"]);
    expected.extend(["--unshare-uts", "--hostname", "localhost"]);
    let shown = named(SHOWN);
    expected.extend(shown.iter().map(String::as_str));
    for (file, path) in [
        ("/given/etc_passwd", "/etc/passwd"),
        ("/given/etc_group", "/etc/group"),
        ("/given/etc_hosts", "/etc/hosts"),
        ("/given/etc_nsswitch.conf", "/etc/nsswitch.conf"),
        ("/given/etc_nix_nix.conf", "/etc/nix/nix.conf"),
    ] {
        expected.extend(["--ro-bind", file, path]);
    }
    expected.extend(["--dev", "/dev", "--proc", "/proc"]);
    expected.extend(["--ro-bind-try", "/elsewhere/store", "/elsewhere/store"]);
    expected.extend(["--bind", "/scratch/run", "/scratch/run", "--bind", "/slot", "/slot"]);
    expected.extend([
        "--dir",
        "/tmp",
        "--dir",
        "/var/empty",
        "--remount-ro",
        "/",
        "--unshare-net",
        "--",
    ]);
    assert_eq!(start, expected);
    // Nothing that holds more than its name says: not the machine's whole tree, its
    // settings, or a folder of people's.
    for wide in ["/", "/etc", "/home", "/run", "/tmp", "/var", "/nix", "/nix/var"] {
        assert!(!SHOWN.contains(&wide), "{wide}");
    }
    // No file is both the machine's and given.
    assert!(GIVEN.iter().all(|(path, _)| !SHOWN.contains(path)));
    // A check that declares a network keeps the machine's, and sees how it looks names up:
    // of that it is given nothing, and it is still the one user.
    let open = namespaces("/store/bin/bwrap", &folders, false, false, &[], given);
    assert!(!open.contains(&"--unshare-net".to_owned()) && open.last().unwrap() == "--");
    let has = |words: &[String], paths: &[&str]| words.windows(paths.len() * 3).any(|some| some == named(paths));
    assert!(has(&open, SHOWN_WITH_NETWORK) && !has(&start, SHOWN_WITH_NETWORK));
    let gives = |path: &str| {
        open.windows(2)
            .any(|two| two[0].starts_with("/given/") && two[1] == path)
    };
    assert!(gives("/etc/passwd") && gives("/etc/nix/nix.conf"), "{open:?}");
    assert!(!gives("/etc/hosts") && !gives("/etc/nsswitch.conf"), "{open:?}");
    // A check that declares it uses the graphics processor has the machine's render
    // devices in its `/dev`, laid over it; one that does not has none of them.
    assert!(!start.iter().any(|word| word.contains("dri")), "{start:?}");
    let rendering = namespaces("/store/bin/bwrap", &folders, true, true, &[], None);
    assert!(has(&rendering, SHOWN_WITH_GPU));
    let devices = rendering.iter().position(|word| word == "--dev").unwrap();
    assert_eq!(
        rendering[devices..devices + 7],
        [
            "--dev",
            "/dev",
            "--proc",
            "/proc",
            "--dev-bind-try",
            "/dev/dri",
            "/dev/dri"
        ]
    );
    // Which processor that is, a pass says: each render device's vendor and device, as the
    // system names them, and nothing where it keeps none.
    let nodes = tempfile::tempdir().unwrap();
    for (node, vendor, device) in [("renderD129", "0x10de", "0x2684"), ("renderD128", "0x1002", "0x1586")] {
        let folder = nodes.path().join(node).join("device");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("vendor"), format!("{vendor}\n")).unwrap();
        fs::write(folder.join("device"), format!("{device}\n")).unwrap();
    }
    fs::create_dir_all(nodes.path().join("card1/device")).unwrap();
    assert_eq!(gpus(nodes.path()), ["1002:1586", "10de:2684"]);
    assert!(gpus(&nodes.path().join("none")).is_empty());
}

/// On Linux a check has files of provable's in place of the machine's own, and runs as one
/// user on a machine of one name: what it reads there is the same whoever runs it, wherever.
/// It cannot write them there. What it makes is still the caller's own.
#[cfg(target_os = "linux")]
#[test]
fn a_check_is_given_the_same_user_and_settings_on_every_machine() {
    use crate::confine::{Confinement, give};
    use std::os::unix::fs::MetadataExt as _;
    let own = tempfile::tempdir().unwrap();
    let own = own.path().canonicalize().unwrap();
    let given = own.join("given");
    give(&given).unwrap();
    let confinement = Confinement::of(false, std::slice::from_ref(&own), false, false, &[], Some(&given));
    // Nested in a sandbox that allows none of provable's own, nothing is given.
    let Confinement::Provable { .. } = confinement else {
        assert_eq!(confinement.reads(), Some("open"));
        return;
    };
    let sh = |script: &str| {
        let ran = confinement
            .command("/bin/sh", &["-c".to_owned(), script.to_owned()])
            .output()
            .unwrap();
        (ran.status.success(), String::from_utf8(ran.stdout).unwrap())
    };
    let read = |file: &str| sh(&format!("while read -r line; do echo \"$line\"; done < {file}")).1;
    for (path, text) in GIVEN {
        assert_eq!(&read(path), text, "{path}");
        assert!(!sh(&format!("echo more >> {path}")).0, "{path} was written");
    }
    assert_eq!(read("/proc/sys/kernel/hostname"), "localhost\n");
    let status = read("/proc/self/status");
    let number = |name: &str| {
        let line = status.lines().find_map(|line| line.strip_prefix(name)).unwrap();
        line.split_whitespace().next().unwrap().to_owned()
    };
    let (user, group) = (number("Uid:"), number("Gid:"));
    // Who that is, the files say.
    let passwd = GIVEN[0].1;
    assert!(passwd.contains(&format!("\ncheck:x:{user}:{group}:")), "{user} {group}");
    assert!(GIVEN[1].1.contains(&format!(":{group}:")), "{group}");
    assert!(sh(&format!("[ -O {0} ] && echo made > {0}/made", own.display())).0);
    let (made, mine) = (fs::metadata(own.join("made")).unwrap(), fs::metadata(&own).unwrap());
    assert_eq!((made.uid(), made.gid()), (mine.uid(), mine.gid()));
}
