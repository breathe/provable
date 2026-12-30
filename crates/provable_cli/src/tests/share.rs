//! Passes one machine or checkout made, found by another (`crate::shared`).

use super::*;

/// A gate shares the passes it read from its own folder, signed by a post-quantum key its
/// hardware holds, beside the builds; and a gate on another machine, which never ran the
/// checks, takes them when the target pins that key: a producer's pass, the manifest of its
/// outputs (which names a family's members) and each member's pass. A shared pass that was
/// changed, or that a key the target does not pin signed, is refused and said to be, never
/// read as no pass.
#[test]
fn a_gate_takes_the_passes_another_machine_shared_signed() {
    use crate::binary_cache::CacheOverride;
    use crate::gate::{GateOptions, gate};
    use provable_judgement::declared::Target;
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let helper = post_quantum_helper(keys.path());
    let made = provable_trust::hardware::Helper {
        program: helper.clone(),
    };
    // Each machine's routes: its own key under the one name the target gives.
    let machine = |name: &str| {
        let (handle, public) = made.make_key_of("mldsa65").unwrap();
        let kept = keys.path().join(format!("{name}.handle"));
        fs::write(&kept, handle).unwrap();
        fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let routes = keys.path().join(format!("{name}.json"));
        fs::write(
            &routes,
            serde_json::json!({
                "schema": "provable.routes.v1",
                "helper": helper,
                "authorities": { "passes": { "domain": "home", "form": "hardware", "source": kept } },
            })
            .to_string(),
        )
        .unwrap();
        (provable_trust::Routes::read(&routes).unwrap(), public)
    };
    let (first_routes, first_key) = machine("first");
    let (second_routes, second_key) = machine("second");

    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    fs::write(src.join("b.txt"), "two\n").unwrap();
    let data = store.path().join("data");
    fs::create_dir(&data).unwrap();
    let compile = acts(
        store.path(),
        "compile",
        &["each *.txt take line $it && write $OUT/$stem $line"],
    );
    let test = acts(
        store.path(),
        "test",
        &["take line $BINARY", "event test name=app::reads_$line outcome=passed"],
    );
    let nix = FakeNix::new(
        store.path(),
        vec![
            Spec {
                each: [("BINARY".to_owned(), "compile".to_owned())].into(),
                ..spec("tests", &test, &data)
            },
            Spec {
                outputs: Some("OUT".into()),
                ..spec("compile", &compile, &src)
            },
        ],
    );
    *nix.head.borrow_mut() = Some("c0ffee".into());
    let target = |pinned: &[&String], authority: Option<&str>| Target {
        checks: [("test-system".to_owned(), vec!["compile".to_owned(), "tests".to_owned()])].into(),
        pass_keys: pinned.iter().map(|key| key.to_string()).collect(),
        pass_authority: authority.map(str::to_owned),
        ..Default::default()
    };
    let gated = |state: &Path, routes: &provable_trust::Routes, target: Target| {
        nix.targets.borrow_mut().insert("main".into(), target);
        gate(
            &nix,
            &GateOptions {
                cache: CacheOverride {
                    url: Some(format!("file://{}", shared.path().display())),
                    public_keys: vec!["test-1:key".into()],
                    routes: routes.clone(),
                },
                cache_root: cache.path().into(),
                ..plain_gate_options(Path::new("."), state)
            },
        )
        .unwrap()
    };
    let passes = || {
        let mut names: Vec<_> = fs::read_dir(shared.path().join("provable/passes"))
            .map(|entries| entries.map(|e| e.unwrap().path()).collect())
            .unwrap_or_default();
        names.sort();
        names
    };

    // The first machine runs the checks and gates: admitted on its own passes, which it
    // shares, each signed by its key, with the manifest of the producer's outputs.
    let first = tempfile::tempdir().unwrap();
    let ran = check(
        &nix,
        &Options {
            cache: cache_in(cache.path()),
            ..plain_options(first.path())
        },
    )
    .unwrap();
    assert!(ran.all_passed(), "{ran:#?}");
    let both = [&first_key, &second_key];
    let report = gated(first.path(), &first_routes, target(&both, Some("passes")));
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert_eq!(report.taken, 0);
    let sharing = report.shared.unwrap().unwrap();
    assert_eq!((sharing.written, sharing.there), (3, 0), "{sharing:?}");
    assert_eq!(passes().len(), 3);
    assert_eq!(
        fs::read_dir(shared.path().join("provable/manifests")).unwrap().count(),
        1
    );
    let one: crate::shared::SharedPass = provable_records::decode(&fs::read(&passes()[0]).unwrap()).unwrap();
    assert_eq!(format!("mldsa65 {}", one.public), first_key);
    assert!(ml_dsa_verifies(
        keys.path(),
        &one.public,
        &crate::shared::signed(&one.key, one.record.as_bytes()),
        &one.signature
    ));
    // Gated again: nothing is signed or written a second time.
    let again = gated(first.path(), &first_routes, target(&both, Some("passes")));
    let sharing = again.shared.unwrap().unwrap();
    assert_eq!((sharing.written, sharing.there), (0, 3), "{sharing:?}");

    // The second machine has run nothing. Without the keys it reads its own folder only.
    let second = tempfile::tempdir().unwrap();
    let alone = gated(second.path(), &second_routes, target(&[], None));
    assert!(!alone.admission.admitted && alone.shared.is_none());
    // With them it is admitted on the first machine's passes, and says whose they are.
    let report = gated(second.path(), &second_routes, target(&both, Some("passes")));
    assert!(report.admission.admitted, "{:#?}", report.admission);
    assert_eq!(report.taken, 3);
    let names: Vec<_> = report.admission.requirements.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["compile", "tests.a", "tests.b"]);
    for requirement in &report.admission.requirements {
        let evidence = requirement.evidence.clone().unwrap();
        assert!(
            evidence.contains("made on another machine") && evidence.contains("signed by mldsa65"),
            "{evidence}"
        );
    }
    // It made no pass, so it shares none; and its own folder holds none still.
    assert_eq!(
        report.shared,
        Some(Ok(crate::shared::Sharing {
            url: format!("file://{}", shared.path().display()),
            written: 0,
            there: 0,
            rechecks: 0,
        }))
    );
    assert!(!second.path().join("passes").exists());
    // What the first machine's tests did is known here, where they never ran, so what a
    // commit claims of them can be judged here.
    let named = ["reads_one".to_owned(), "reads_two".to_owned(), "reads_three".to_owned()];
    assert_eq!(
        crate::claims::holders(second.path(), "main", "c0ffee", &named),
        [
            ("app::reads_one".to_owned(), "tests.a".to_owned()),
            ("app::reads_two".to_owned(), "tests.b".to_owned())
        ]
    );

    // The evidence behind that admission, read on the second machine. As it stands, each
    // pass is taken on the admission's word that a pinned key signed it. Asked to, it
    // reads each from where the admission says they are shared and checks the signature
    // itself, against the keys the admission pinned: then it knows the pass's own key and
    // how its run was confined, as for a pass of its own.
    let evidence = |shared: bool| {
        crate::evidence::gather_at(
            &crate::evidence::Options {
                flake: PathBuf::from("."),
                state: second.path().into(),
                target: "main".into(),
                commit: None,
                shared,
            },
            "c0ffee".into(),
        )
        .unwrap()
    };
    let on_its_word = evidence(false);
    assert!(crate::evidence::complete(&on_its_word), "{on_its_word:#?}");
    for requirement in &on_its_word.requirements {
        let pass = requirement.pass.as_ref().unwrap();
        assert!(
            pass.held.is_none() && pass.signed_by.is_some() && pass.read_from.is_none(),
            "{pass:#?}"
        );
    }
    let read = evidence(true);
    assert!(crate::evidence::complete(&read), "{read:#?}");
    for requirement in &read.requirements {
        let pass = requirement.pass.as_ref().unwrap();
        assert_eq!(pass.held.as_ref(), Some(&pass.named), "{pass:#?}");
        assert_eq!(
            pass.read_from,
            Some(format!("file://{}", shared.path().display())),
            "{pass:#?}"
        );
        assert_eq!(
            pass.signed_by.as_ref().map(|key| format!("mldsa65 {key}")),
            Some(first_key.clone())
        );
        assert!(pass.confined.is_some() && pass.run.is_some(), "{pass:#?}");
    }
    // A shared pass that was changed since is not taken on the admission's word: the
    // chain does not hold, and says what was found.
    let kept = fs::read(&passes()[0]).unwrap();
    let mut changed: crate::shared::SharedPass = provable_records::decode(&kept).unwrap();
    changed.record = changed.record.replace("\"run\"", "\"run\" ");
    fs::write(&passes()[0], provable_records::encode(&changed).unwrap()).unwrap();
    let forged = evidence(true);
    assert!(!crate::evidence::complete(&forged), "{forged:#?}");
    let gaps = crate::evidence::gaps(&forged).join("\n");
    assert!(gaps.contains("does not verify"), "{gaps}");
    assert!(crate::evidence::complete(&evidence(false)));
    fs::write(&passes()[0], kept).unwrap();

    // What the first machine sees of its passes when it runs them again is evidence too,
    // and reaches the second the same way: the first's next gate shares each run signed,
    // once, and the second's evidence counts the runs it finds signed by a pinned key.
    let observes = |run: &str, key: &str, agreed: bool| {
        let name = provable_records::Name::new(format!("rechecks/{key}/{run}.json")).unwrap();
        let observed = provable_judgement::Recheck {
            key: key.into(),
            check: "compile".into(),
            pass_run: ran.run.clone(),
            run: run.into(),
            state: if agreed { "Succeeded" } else { "Failed" }.into(),
            agreed,
            outputs_agreed: None,
            observed: None,
            system_version: None,
        };
        provable_records::create(&DirectoryStore::new(first.path()), &name, &observed).unwrap();
        name
    };
    let compiled = read.requirements[0].pass.as_ref().unwrap().named.clone();
    observes("20300101T000000000Z-1", &compiled, true);
    let sharing = gated(first.path(), &first_routes, target(&both, Some("passes")))
        .shared
        .unwrap()
        .unwrap();
    assert_eq!(sharing.rechecks, 1, "{sharing:?}");
    let again = gated(first.path(), &first_routes, target(&both, Some("passes")))
        .shared
        .unwrap()
        .unwrap();
    assert_eq!(again.rechecks, 0, "{again:?}");
    let seen = evidence(true);
    let pass = seen.requirements[0].pass.as_ref().unwrap();
    assert_eq!((pass.runs, pass.failed, pass.elsewhere), (1, 0, 1), "{pass:#?}");
    assert!(crate::evidence::complete(&seen));
    // The first machine then sees it fail. Its own gate refuses the pass; what it shared
    // of it before stands, and once the failure is shared the second machine's chain does
    // not hold either, though no record on the second machine changed. Read on the
    // admission's word alone, it still would.
    let failed = observes("20300101T000001000Z-1", &compiled, false);
    let signer = provable_trust::hardware::Key {
        helper: provable_trust::hardware::Helper {
            program: helper.clone(),
        },
        handle: keys.path().join("first.handle"),
    };
    let place = crate::shared::Place {
        objects: crate::objects::Objects::of(&format!("file://{}", shared.path().display())).unwrap(),
        url: format!("file://{}", shared.path().display()),
        reads: None,
        keys: vec![first_key.clone(), second_key.clone()],
        project: None,
    };
    let pass_name = provable_records::Name::new(format!("passes/{compiled}.json")).unwrap();
    let written = crate::shared::share_rechecks(
        &DirectoryStore::new(first.path()),
        &place,
        None,
        &signer,
        std::slice::from_ref(&pass_name),
    )
    .unwrap();
    assert_eq!(written, 1);
    let seen = evidence(true);
    let pass = seen.requirements[0].pass.as_ref().unwrap();
    assert_eq!((pass.runs, pass.failed, pass.elsewhere), (2, 1, 2), "{pass:#?}");
    assert!(pass.newest_failed && !crate::evidence::complete(&seen), "{seen:#?}");
    assert!(crate::evidence::complete(&evidence(false)));
    // The second machine's gate reads the same: the pass it takes from the first last
    // failed there, so it is not taken, though this machine never ran the check.
    let refused = gated(second.path(), &second_routes, target(&both, Some("passes")));
    assert!(!refused.admission.admitted, "{:#?}", refused.admission.requirements);
    let why = refused.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("its newest run under this key failed (run 20300101T000001000Z-1, on another machine"),
        "{why}"
    );
    // A shared run that a pinned key did not sign is said, not passed over or counted.
    let shared_run = shared
        .path()
        .join(format!("provable/rechecks/{compiled}/20300101T000001000Z-1.json"));
    let kept = fs::read(&shared_run).unwrap();
    let mut changed: crate::shared::SharedRecheck = provable_records::decode(&kept).unwrap();
    changed.record = changed.record.replace("\"agreed\":false", "\"agreed\":true");
    fs::write(&shared_run, provable_records::encode(&changed).unwrap()).unwrap();
    let forged = evidence(true);
    let pass = forged.requirements[0].pass.as_ref().unwrap();
    assert!(
        pass.unseen
            .as_deref()
            .is_some_and(|why| why.contains("does not verify")),
        "{pass:#?}"
    );
    // Nor does the gate pass it over: it may say the pass failed.
    let unread = gated(second.path(), &second_routes, target(&both, Some("passes")));
    assert!(!unread.admission.admitted);
    let why = unread.admission.requirements[0].why.clone().unwrap();
    assert!(
        why.contains("what was seen of it since cannot be read") && why.contains("does not verify"),
        "{why}"
    );
    // The failure is taken back out, so that what follows is as it was: the one run of it
    // again that passed is counted, and the gate admits.
    fs::remove_file(&shared_run).unwrap();
    fs::remove_file(first.path().join(failed.as_str())).unwrap();
    let held = gated(second.path(), &second_routes, target(&both, Some("passes")));
    assert!(held.admission.admitted, "{:#?}", held.admission.requirements);

    // A target that pins only another key takes none of them, and says which key signed.
    let unpinned = gated(second.path(), &second_routes, target(&[&second_key], Some("passes")));
    assert!(!unpinned.admission.admitted);
    let why = unpinned.admission.requirements[0].why.clone().unwrap();
    assert!(why.contains("not among the target's passKeys"), "{why}");

    // A machine whose key the target does not pin signs nothing, and says so: no gate would
    // take what it signed. Once the target pins it, the pass that was missing is shared.
    fs::remove_file(&passes()[0]).unwrap();
    let stranger = gated(first.path(), &first_routes, target(&[&second_key], Some("passes")));
    assert!(stranger.admission.admitted);
    let Some(Err(why)) = stranger.shared else {
        panic!("{:?}", stranger.shared)
    };
    assert!(why.contains("is not among the target's passKeys"), "{why}");
    assert_eq!(passes().len(), 2);
    let sharing = gated(first.path(), &first_routes, target(&both, Some("passes")))
        .shared
        .unwrap()
        .unwrap();
    assert_eq!((sharing.written, sharing.there), (1, 2), "{sharing:?}");

    // A shared pass that was changed after it was signed does not verify: refused, and said.
    for path in passes() {
        let text = fs::read_to_string(&path).unwrap();
        let mut pass: crate::shared::SharedPass = provable_records::decode(text.as_bytes()).unwrap();
        pass.record = pass.record.replace("\"run\":\"", "\"run\":\"x");
        fs::write(&path, provable_records::encode(&pass).unwrap()).unwrap();
    }
    let changed = gated(second.path(), &second_routes, target(&both, Some("passes")));
    assert!(!changed.admission.admitted);
    let why = changed.admission.requirements[0].why.clone().unwrap();
    assert!(why.contains("does not verify"), "{why}");
}

/// What is kept beside a binary cache in an object store is read and written by a GET and a
/// PUT that `curl` signs with the key and secret of the authority's profile, as the store's
/// URL names it: an object that is not there is none, one that is there is not written
/// again, and a store that refuses says what it answered and to which authority.
#[test]
fn objects_beside_a_cache_are_read_and_written_with_signed_requests() {
    use crate::objects::Objects;
    use std::io::{BufRead as _, Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let requests = seen.clone();
    // The store: it answers a request signed with the key it knows, and no other.
    std::thread::spawn(move || {
        let mut kept = std::collections::BTreeMap::<String, Vec<u8>>::new();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = std::io::BufReader::new(stream.try_clone().unwrap());
            let mut head = String::new();
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let header = |name: &str| {
                head.lines().find_map(|l| {
                    l.to_ascii_lowercase()
                        .starts_with(name)
                        .then(|| l[name.len()..].trim().to_owned())
                })
            };
            let mut body = vec![0; header("content-length:").and_then(|n| n.parse().ok()).unwrap_or(0)];
            reader.read_exact(&mut body).unwrap();
            requests.lock().unwrap().push(head.clone());
            let mut words = head.split_whitespace();
            let (method, path) = (words.next().unwrap().to_owned(), words.next().unwrap().to_owned());
            let signed = header("authorization:")
                .is_some_and(|a| a.starts_with("AWS4-HMAC-SHA256 Credential=AKEY/") && a.contains("/eu-test-1/s3/"));
            let (status, answer) = match (signed, method.as_str()) {
                (false, _) => ("403 Forbidden", b"<Code>AccessDenied</Code>".to_vec()),
                (true, "DELETE") => {
                    kept.remove(&path);
                    ("204 No Content", vec![])
                }
                (true, "PUT") => {
                    kept.insert(path, body);
                    ("200 OK", vec![])
                }
                // A listing, as an object store gives one: two names to a page, the next
                // page asked for by the token the last one gave.
                (true, _) if path.contains("?") => {
                    let query = path.split_once('?').unwrap().1;
                    let asked = |name: &str| {
                        query
                            .split('&')
                            .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
                            .map(|value| value.replace("%2F", "/"))
                    };
                    let prefix = format!("/bucket/{}", asked("prefix").unwrap_or_default());
                    let from: usize = asked("continuation-token").and_then(|at| at.parse().ok()).unwrap_or(0);
                    // With a delimiter, only what is directly in the folder.
                    let direct = asked("delimiter").is_some();
                    let names: Vec<&String> = kept
                        .keys()
                        .filter(|name| name.starts_with(&prefix) && !(direct && name[prefix.len()..].contains('/')))
                        .collect();
                    let mut page = String::from("<ListBucketResult>");
                    for name in names.iter().skip(from).take(2) {
                        page.push_str(&format!(
                            "<Contents><Key>{}</Key><LastModified>2026-12-20T17:00:56.224Z</LastModified></Contents>",
                            name.trim_start_matches("/bucket/")
                        ));
                    }
                    match names.len() > from + 2 {
                        true => page.push_str(&format!(
                            "<IsTruncated>true</IsTruncated><NextContinuationToken>{}</NextContinuationToken>",
                            from + 2
                        )),
                        false => page.push_str("<IsTruncated>false</IsTruncated>"),
                    }
                    page.push_str("</ListBucketResult>");
                    ("200 OK", page.into_bytes())
                }
                (true, _) => match kept.get(&path) {
                    Some(bytes) => ("200 OK", bytes.clone()),
                    None => ("404 Not Found", b"<Code>NoSuchKey</Code>".to_vec()),
                },
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                answer.len()
            )
            .unwrap();
            stream.write_all(&answer).unwrap();
        }
    });

    let keys = tempfile::tempdir().unwrap();
    let credentials = |name: &str, key: &str| {
        let file = keys.path().join(name);
        fs::write(
            &file,
            format!("[default]\naws_access_key_id = OTHER\naws_secret_access_key = other\n\n[cache]\naws_access_key_id = {key}\naws_secret_access_key = a-secret-word\n"),
        )
        .unwrap();
        fs::set_permissions(&file, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        provable_trust::Routes::parse(&format!("{name}={}", file.display()))
            .unwrap()
            .acquire(name)
            .unwrap()
    };
    let writer = credentials("writer", "AKEY");
    let stranger = credentials("stranger", "ZKEY");
    let objects = Objects::of(&format!(
        "s3://bucket?endpoint=http://{address}&region=eu-test-1&profile=cache"
    ))
    .unwrap();
    let name = "provable/passes/abc.json";
    assert_eq!(objects.named(name), format!("http://{address}/bucket/{name}"));

    assert_eq!(objects.get(name, Some(&writer)), Ok(None));
    assert_eq!(objects.put(name, b"{\"a\":1}\n", Some(&writer)), Ok(true));
    assert_eq!(objects.get(name, Some(&writer)), Ok(Some(b"{\"a\":1}\n".to_vec())));
    // It is there: left as it is.
    assert_eq!(objects.put(name, b"other", Some(&writer)), Ok(false));
    assert_eq!(objects.get(name, Some(&writer)), Ok(Some(b"{\"a\":1}\n".to_vec())));
    // The body's hash is what the request was signed over, and the secret is in none.
    let seen = seen.lock().unwrap().clone();
    let put = seen.iter().find(|head| head.starts_with("PUT ")).unwrap();
    use sha2::Digest as _;
    let digest: String = sha2::Sha256::digest(b"{\"a\":1}\n")
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert!(
        put.to_ascii_lowercase()
            .contains(&format!("x-amz-content-sha256: {digest}")),
        "{put}"
    );
    assert!(seen.iter().all(|head| !head.contains("a-secret-word")), "{seen:?}");

    // What is under a folder is listed, over as many pages as the store gives, and
    // nothing of another folder is; a folder with nothing is empty.
    for run in ["a", "b", "c"] {
        let name = format!("provable/rechecks/key/{run}.json");
        assert_eq!(objects.put(&name, b"{}", Some(&writer)), Ok(true));
    }
    assert_eq!(
        objects.list("provable/rechecks/key", Some(&writer)).unwrap(),
        [
            "provable/rechecks/key/a.json",
            "provable/rechecks/key/b.json",
            "provable/rechecks/key/c.json"
        ]
    );
    assert_eq!(objects.list("provable/passes", Some(&writer)).unwrap(), [name]);
    // Listed with when each was written, only what is directly in a folder: the top, or
    // one below it.
    let written = std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_797_786_056_224);
    let top = objects.listed("", Some(&writer)).unwrap();
    assert!(top.is_empty(), "{top:?}");
    assert_eq!(objects.put("abc.narinfo", b"StorePath: x", Some(&writer)), Ok(true));
    let top = objects.listed("", Some(&writer)).unwrap();
    assert_eq!(
        top,
        [crate::objects::Listed {
            name: "abc.narinfo".into(),
            written
        }]
    );
    assert_eq!(objects.listed("provable/rechecks/key", Some(&writer)).unwrap().len(), 3);
    assert_eq!(objects.listed("provable/rechecks", Some(&writer)).unwrap(), vec![]);
    // Replaced, over what is there; and deleted, which is done whether or not it was there.
    objects
        .replace("provable/holds/x/main.json", b"one", Some(&writer))
        .unwrap();
    objects
        .replace("provable/holds/x/main.json", b"two", Some(&writer))
        .unwrap();
    assert_eq!(
        objects.get("provable/holds/x/main.json", Some(&writer)),
        Ok(Some(b"two".to_vec()))
    );
    objects.delete("abc.narinfo", Some(&writer)).unwrap();
    objects.delete("abc.narinfo", Some(&writer)).unwrap();
    assert_eq!(objects.get("abc.narinfo", Some(&writer)), Ok(None));
    let refused = objects
        .delete("provable/holds/x/main.json", Some(&stranger))
        .unwrap_err();
    assert!(refused.contains("answered 403 to the authority stranger"), "{refused}");
    assert_eq!(
        objects.list("provable/rechecks/other", Some(&writer)).unwrap(),
        Vec::<String>::new()
    );
    let refused = objects.list("provable/passes", Some(&stranger)).unwrap_err();
    assert!(refused.contains("answered 403 to the authority stranger"), "{refused}");

    // Refused: what the store answered, and to whom; with no credentials, said so.
    let refused = objects.get(name, Some(&stranger)).unwrap_err();
    assert!(
        refused.contains("answered 403 to the authority stranger") && refused.contains("AccessDenied"),
        "{refused}"
    );
    let refused = objects.put("provable/passes/new.json", b"x", None).unwrap_err();
    assert!(
        refused.contains("answered 403 to a request with no credentials"),
        "{refused}"
    );
    // An authority whose file has no such profile: said, and nothing is asked.
    let other = Objects::of(&format!("s3://bucket?endpoint=http://{address}&profile=absent")).unwrap();
    let refused = other.get(name, Some(&writer)).unwrap_err();
    assert!(
        refused.contains("no key and secret for the profile \"absent\""),
        "{refused}"
    );

    // Other shapes of URL: a folder, a store with no endpoint, and a kind that keeps none.
    assert_eq!(
        Objects::of("file:///srv/cache?x=1"),
        Ok(Objects::Folder("/srv/cache".into()))
    );
    assert_eq!(
        Objects::of("s3://b?region=eu-west-1").unwrap().named("n"),
        "https://b.s3.eu-west-1.amazonaws.com/n"
    );
    assert!(
        Objects::of("https://cache.example")
            .unwrap_err()
            .contains("neither a folder")
    );
}

/// A pass made in one checkout is found from every other on the machine, since its key says
/// all that was run: a producer's with the outputs it names, and its consumer's. It says
/// where it was made, a gate there admits on it, and it stands when that checkout is gone.
/// The newest run under a key decides, wherever it was: after a failure in one checkout the
/// check runs again in another, and after it passes there it is taken in the first.
#[test]
fn a_pass_made_in_one_checkout_is_found_from_another() {
    use crate::gate::{GateOptions, gate};
    use provable_judgement::declared::Target;
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let compile = acts(
        store.path(),
        "compile",
        &["take line a.txt", "write $OUT/copy.txt $line"],
    );
    let link = acts(
        store.path(),
        "link",
        &["take line $OBJECTS/copy.txt", "say linked $line"],
    );
    // What it reads is no part of its key.
    let flag = store.path().join("flag");
    let unsure = acts(store.path(), "unsure", &["file $1 absent"]);
    let nix = || {
        let nix = FakeNix::new(
            store.path(),
            vec![
                Spec {
                    outputs: Some("OUT".into()),
                    ..spec("compile", &compile, &src)
                },
                Spec {
                    consumes: [("OBJECTS".to_owned(), "compile".to_owned())].into(),
                    ..spec("link", &link, &src)
                },
                Spec {
                    command: vec![unsure.clone(), flag.display().to_string()],
                    realise: vec![],
                    ..spec("unsure", &unsure, &src)
                },
            ],
        );
        *nix.head.borrow_mut() = Some("c0ffee".into());
        nix
    };
    let of = |checkout: &Path, only: &[&str], recheck: bool| {
        let options = Options {
            flake: checkout.into(),
            only: only.iter().map(|name| name.to_string()).collect(),
            cache: CacheConfig {
                root: cache.path().into(),
                budget: None,
                slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
            },
            recheck,
            ..plain_options(&checkout.join(".provable"))
        };
        let report = check(&nix(), &options).unwrap();
        let ended = report.outcomes.into_iter();
        ended
            .map(|outcome| (outcome.name, outcome.record))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let made = of(first.path(), &[], false);
    assert!(
        made.values().all(|record| record.state == State::Succeeded),
        "{made:#?}"
    );
    // One passes there and then does not: what is known of the key is that it does not pass.
    fs::write(&flag, "").unwrap();
    assert_eq!(of(first.path(), &["unsure"], true)["unsure"].state, State::Failed);
    fs::remove_file(&flag).unwrap();

    let there = first
        .path()
        .join(".provable")
        .canonicalize()
        .unwrap()
        .display()
        .to_string();
    let found = of(second.path(), &[], false);
    for name in ["compile", "link"] {
        let (made, found) = (&made[name], &found[name]);
        assert_eq!(found.state, State::Reused, "{found:#?}");
        assert!(found.processes.is_empty() && found.key == made.key);
        assert_eq!(found.output["reuse"]["run"], made.run);
        assert_eq!(found.output["found_in"], there);
    }
    assert_eq!(
        found["compile"].output["outputs"]["path"],
        made["compile"].output["outputs"]["path"]
    );
    assert_eq!(found["unsure"].state, State::Succeeded);
    assert!(!found["unsure"].output.contains_key("found_in"));

    // It fails there again, after its pass here: the newest run decides wherever it was, so
    // it runs here again, and passing here it is taken there.
    assert_eq!(of(second.path(), &["unsure"], false)["unsure"].state, State::Reused);
    fs::write(&flag, "").unwrap();
    assert_eq!(of(first.path(), &["unsure"], true)["unsure"].state, State::Failed);
    fs::remove_file(&flag).unwrap();
    let mended = of(second.path(), &["unsure"], false).remove("unsure").unwrap();
    assert_eq!(mended.state, State::Succeeded);
    assert_eq!(mended.output["reuse"]["outcome"], "contradicted");
    assert_eq!(of(first.path(), &["unsure"], false)["unsure"].state, State::Reused);

    // The first checkout goes. What was found stands on its own, for a run and for a gate.
    first.close().unwrap();
    let again = of(second.path(), &[], false);
    assert!(again.values().all(|record| record.state == State::Reused), "{again:#?}");
    let nix = nix();
    let target = Target {
        checks: [("test-system".to_owned(), vec!["compile".to_owned(), "link".to_owned()])].into(),
        ..Default::default()
    };
    nix.targets.borrow_mut().insert("main".into(), target);
    let report = gate(
        &nix,
        &GateOptions {
            cache_root: cache.path().into(),
            wait: None,
            publish: false,
            ..plain_gate_options(second.path(), &second.path().join(".provable"))
        },
    )
    .unwrap();
    assert!(report.admission.admitted, "{:#?}", report.admission);
}

/// What a machine shared stands for as long as the key that signed it is pinned. Once that
/// key is replaced, its word is taken by no one, and the machine that has the same records
/// shares them again under its new key: a pass, and each run of it again.
#[test]
fn what_a_replaced_key_signed_is_shared_again_under_the_key_that_replaced_it() {
    use crate::shared::{Place, Runs, share, share_rechecks};
    let store = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let helper = provable_trust::hardware::Helper {
        program: post_quantum_helper(keys.path()),
    };
    let key = |name: &str| {
        let (handle, public) = helper.make_key_of("mldsa65").unwrap();
        let kept = keys.path().join(name);
        fs::write(&kept, handle).unwrap();
        fs::set_permissions(&kept, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
        let signer = provable_trust::hardware::Key {
            helper: helper.clone(),
            handle: kept,
        };
        (signer, public)
    };
    let (before, before_key) = key("before");
    let (after, after_key) = key("after");
    let url = format!("file://{}", shared.path().display());
    let place = |pinned: &[&String]| Place {
        objects: crate::objects::Objects::of(&url).unwrap(),
        url: url.clone(),
        reads: None,
        keys: pinned.iter().map(|key| key.to_string()).collect(),
        project: None,
    };

    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one\n").unwrap();
    let nix = FakeNix::new(
        store.path(),
        vec![spec("unit", &acts(store.path(), "unit", &["say done"]), &src)],
    );
    let ran = check(
        &nix,
        &Options {
            cache: cache_in(cache.path()),
            ..plain_options(state.path())
        },
    )
    .unwrap();
    assert!(ran.all_passed(), "{ran:#?}");
    let local = DirectoryStore::new(state.path());
    let passes = local.list(&provable_records::Name::new("passes").unwrap()).unwrap();
    let [pass] = passes.as_slice() else {
        panic!("{passes:?}")
    };
    let of = pass.to_string();
    let of = of.trim_start_matches("passes/").trim_end_matches(".json");
    // It ran again twice: a run whose record the machine no longer keeps later, and one it
    // does.
    let again = |run: &str| {
        let recheck = provable_judgement::Recheck {
            key: of.into(),
            check: "unit".into(),
            pass_run: ran.run.clone(),
            run: run.into(),
            state: "Succeeded".into(),
            agreed: true,
            outputs_agreed: None,
            observed: None,
            system_version: None,
        };
        let name = provable_records::Name::new(format!("rechecks/{of}/{run}.json")).unwrap();
        provable_records::create(&local, &name, &recheck).unwrap();
        state.path().join(name.to_string())
    };
    let dropped = again("20300101T000000000Z-1");
    again("20300102T000000000Z-1");

    // How many passes and runs of them again were written, by which key, for whom.
    let shares = |signer: &provable_trust::hardware::Key, pinned: &[&String]| {
        let place = place(pinned);
        let sharing = share(&local, &place, None, signer, &passes).unwrap();
        let runs = share_rechecks(&local, &place, None, signer, &passes).unwrap();
        (sharing.written, sharing.there, runs)
    };
    // What a machine that has none of these records makes of what is shared.
    let nothing = tempfile::tempdir().unwrap();
    let elsewhere = DirectoryStore::new(nothing.path());
    let read = |pinned: &[&String]| {
        let place = place(pinned);
        let runs = Runs::of(&elsewhere, of, Some(&place));
        let signed = place.take(pass).map(|taken| taken.unwrap().signed.unwrap().public);
        (signed, runs.runs.len(), runs.unseen)
    };
    let line = |key: &String| key.trim_start_matches("mldsa65 ").to_owned();

    assert_eq!(shares(&before, &[&before_key]), (1, 0, 2));
    // While both keys are pinned, what the first signed stands.
    assert_eq!(shares(&after, &[&before_key, &after_key]), (0, 1, 0));
    assert_eq!(read(&[&before_key, &after_key]), (Ok(line(&before_key)), 2, None));

    // The first is no longer pinned: the pass it signed is refused, and said to be, and the
    // runs it signed count for nothing.
    let (signed, runs, unseen) = read(&[&after_key]);
    assert!(signed.unwrap_err().contains("not among the target's passKeys"));
    assert_eq!((runs, unseen), (0, None));
    // The machine writes its own over it, once; a run it has no record of now stays as it
    // was, and is in no one's way.
    fs::remove_file(dropped).unwrap();
    assert_eq!(shares(&after, &[&after_key]), (1, 0, 1));
    assert_eq!(read(&[&after_key]), (Ok(line(&after_key)), 1, None));
    assert_eq!(shares(&after, &[&after_key]), (0, 1, 0));
}
