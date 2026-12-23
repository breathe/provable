use crate::*;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, Barrier};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Pass {
    zeta: u32,
    alpha: String,
}

impl Schema for Pass {
    const SCHEMA: &'static str = "test.pass.v1";
}

fn name(s: &str) -> Name {
    Name::new(s).unwrap()
}

#[test]
fn encoding_is_canonical() {
    let bytes = encode(&Pass {
        zeta: 1,
        alpha: "a".into(),
    })
    .unwrap();
    assert_eq!(
        String::from_utf8(bytes).unwrap(),
        "{\"alpha\":\"a\",\"schema\":\"test.pass.v1\",\"zeta\":1}\n"
    );
}

#[test]
fn decode_refuses_another_schema_or_none() {
    let other = b"{\"schema\":\"test.pass.v2\",\"zeta\":1,\"alpha\":\"a\"}";
    assert!(matches!(
        decode::<Pass>(other),
        Err(Error::Schema { found: Some(_), .. })
    ));
    let none = b"{\"zeta\":1,\"alpha\":\"a\"}";
    assert!(matches!(decode::<Pass>(none), Err(Error::Schema { found: None, .. })));
    let pass = Pass {
        zeta: 7,
        alpha: "b".into(),
    };
    assert_eq!(decode::<Pass>(&encode(&pass).unwrap()).unwrap(), pass);
}

/// A later version of a record is refused whole, though every field this one knows is
/// there, and the refusal says that a later program wrote it and what to read it with. An
/// earlier version, or another type, is not said to be a later one.
#[test]
fn a_later_version_is_refused_and_said_to_be_one() {
    let refusal = |schema: &str| {
        let bytes = format!("{{\"schema\":\"{schema}\",\"zeta\":1,\"alpha\":\"a\"}}");
        let error = decode::<Pass>(bytes.as_bytes()).unwrap_err();
        assert!(matches!(&error, Error::Schema { found: Some(found), .. } if found == schema));
        error.to_string()
    };
    for later in ["test.pass.v2", "test.pass.v10"] {
        let said = refusal(later);
        assert!(
            said.contains(&format!("a {later}, which a later provable wrote")),
            "{said}"
        );
        assert!(
            said.contains("none after test.pass.v1") && said.contains("read it with that provable"),
            "{said}"
        );
    }
    for other in ["test.pass.v0", "test.other.v2", "test.pass", "test.pass.vx"] {
        assert_eq!(
            refusal(other),
            format!("record schema is {other}, expected test.pass.v1")
        );
    }
}

/// A record read back is the record that was written, to the last bit of each number: over
/// times of the sizes a step measures, which are sums and products and so rarely short.
#[test]
fn a_record_read_back_is_the_one_written() {
    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Took {
        seconds: f64,
    }
    impl Schema for Took {
        const SCHEMA: &'static str = "test.took.v1";
    }
    // The two a step's record was seen to lose, then a spread of others.
    let seen = [0.0027078749999999998, 0.0023843749999999998];
    let others = (1..20_000u64).map(|n| (n * 7_919 + n * n) as f64 * 1e-9);
    for seconds in seen.into_iter().chain(others) {
        let took = Took { seconds };
        let read: Took = decode(&encode(&took).unwrap()).unwrap();
        assert_eq!(read, took);
    }
}

#[test]
fn names_are_plain_relative_paths() {
    for good in ["a", "verdicts/abc.json", "runs/2026-11-23/step_01.json"] {
        assert!(Name::new(good).is_ok(), "{good}");
    }
    for bad in [
        "", "/a", "a/", "a//b", "../a", "a/../b", ".hidden", "a/.tmp", "a b", "a\\b", "ä",
    ] {
        assert!(matches!(Name::new(bad), Err(Error::InvalidName { .. })), "{bad:?}");
    }
}

#[test]
fn a_record_is_created_once_confirmed_with_its_bytes_and_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let store = DirectoryStore::new(dir.path());
    let n = name("verdicts/k1.json");
    let first = Pass {
        zeta: 1,
        alpha: "first".into(),
    };

    assert_eq!(read::<Pass>(&store, &n).unwrap(), None);
    assert_eq!(create(&store, &n, &first).unwrap(), Created::New);
    assert_eq!(create(&store, &n, &first).unwrap(), Created::Confirmed);
    let refused = create(
        &store,
        &n,
        &Pass {
            zeta: 2,
            alpha: "second".into(),
        },
    );
    assert!(matches!(refused, Err(Error::Conflict { .. })), "{refused:?}");
    assert_eq!(read::<Pass>(&store, &n).unwrap(), Some(first));

    assert_eq!(store.list(&name("verdicts")).unwrap(), vec![n.clone()]);
    assert_eq!(store.list(&name("absent")).unwrap(), []);

    // Only the record remains: no temporary file is left beside it.
    let names: Vec<_> = std::fs::read_dir(dir.path().join("verdicts"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["k1.json"]);
}

#[test]
fn concurrent_writers_of_one_name_leave_exactly_one_record() {
    let dir = tempfile::tempdir().unwrap();
    let writers = 8;
    let barrier = Arc::new(Barrier::new(writers));
    // Every writer is spawned before any is joined, so all of them meet at the barrier.
    let handles: Vec<_> = (0..writers)
        .map(|i| {
            let store = DirectoryStore::new(dir.path());
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                // Half the writers offer the same bytes, half offer their own.
                let bytes = if i % 2 == 0 {
                    b"same\n".to_vec()
                } else {
                    format!("own {i}\n").into_bytes()
                };
                (bytes.clone(), store.create(&name("race.json"), &bytes))
            })
        })
        .collect();
    let outcomes: Vec<_> = handles.into_iter().map(|t| t.join().unwrap()).collect();

    let stored = DirectoryStore::new(dir.path())
        .read(&name("race.json"))
        .unwrap()
        .unwrap();
    let new = outcomes.iter().filter(|(_, o)| matches!(o, Ok(Created::New))).count();
    assert_eq!(new, 1, "exactly one writer creates the record");
    for (bytes, outcome) in &outcomes {
        match outcome {
            Ok(_) => assert_eq!(
                bytes, &stored,
                "a writer told New or Confirmed offered the stored bytes"
            ),
            Err(Error::Conflict { .. }) => assert_ne!(bytes, &stored),
            Err(other) => panic!("unexpected {other}"),
        }
    }
}

/// The names made from a hash are kept on disk and in shared records: they stay as they are.
#[test]
fn a_hash_is_spelled_as_records_already_name_things_by_it() {
    let whole = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(crate::hash("abc"), whole);
    assert_eq!(crate::digest("abc"), whole[..16]);
    assert_eq!(crate::hex(&[0, 10, 255]), "000aff");
}
