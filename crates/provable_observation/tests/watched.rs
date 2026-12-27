//! A run that is watched, with an observer that says what each test has it say.

use provable_observation::observer::{Asked, Commanded, KEPT_BYTES, Observer, probe_name};
use serde_json::json;
use std::io::{Read, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;

/// A run's processes may open the same few files millions of times. All of it is counted, and
/// the run's file never holds more of it than is kept once the run is over: a run writes no
/// disk full on its way.
#[test]
fn a_run_that_does_a_great_deal_writes_little_of_it_down() {
    let folder = tempfile::tempdir().unwrap();
    let folder = folder.path().canonicalize().unwrap();
    // A socket's path may hold about a hundred bytes, and the folder's may be longer.
    std::env::set_current_dir(&folder).unwrap();
    let socket = PathBuf::from("s");
    let listener = UnixListener::bind(&socket).unwrap();
    let out = folder.join("observed.jsonl");
    let root = std::process::id();
    let leader = i64::from(root) + 1;
    let (probe, written) = (folder.join(probe_name()), out.clone());
    let (said, told) = std::sync::mpsc::channel();
    let collector = std::thread::spawn(move || {
        let (mut asker, _) = listener.accept().unwrap();
        let mut say = |line: serde_json::Value| asker.write_all(format!("{line}\n").as_bytes()).unwrap();
        say(json!({"kind":"observer","name":"n","version":"1","ready":true,"follows":["descendants"]}));
        while !probe.exists() {
            std::thread::yield_now();
        }
        say(json!({"kind":"open","at_ms":1,"pid":root,"path":probe,"mode":"r"}));
        say(json!({"kind":"fork","at_ms":100,"pid":leader,"ppid":root}));
        let mut largest = 0;
        for opened in 0..60_000 {
            let path = format!("/etc/{}", opened % 3);
            say(json!({"kind":"open","at_ms":150,"pid":leader,"path":path,"mode":"r"}));
            largest = largest.max(std::fs::metadata(&written).map_or(0, |file| file.len()));
        }
        say(json!({"kind":"mark","at_ms":300}));
        said.send(largest).unwrap();
        asker.read_to_end(&mut vec![]).unwrap();
        let _ = asker.write_all(b"{\"kind\":\"observed\",\"ended\":\"lease\"}\n");
    });
    let observer = Observer::start(&Asked::Collector(socket), &folder, &[]).unwrap();
    let ran = Commanded {
        place: observer.place(),
        leader: Some(leader),
        started_ms: 100,
        ended_ms: 200,
    };
    let largest = told.recv().unwrap();
    let own: [PathBuf; 0] = [];
    let (observed, _) = observer.step(&ran, &own, None, None).unwrap();
    assert_eq!(
        (observed.processes, observed.opens, observed.behind),
        (1, 60_000, false)
    );
    assert_eq!(
        observed.paths,
        ["/etc/0", "/etc/1", "/etc/2"].map(|path| (path.to_owned(), "r".to_owned()))
    );
    assert!(largest <= KEPT_BYTES, "the run's file held {largest} bytes");
    assert!(observer.end(), "it said its last");
    assert!(!out.exists());
    collector.join().unwrap();
}
