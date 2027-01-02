//! The Nix library a project declares its checks with, by real Nix.

use super::*;

/// Real Nix: what Cargo and nextest say of a workspace is laid beside each test binary with
/// the slot's paths replaced by the fixed ones, in a time that does not grow with how much
/// is said times how often the slot is named. Cargo's description here is over 3 MB and
/// names the slot over a thousand times, by examples that need a feature nothing turns on.
#[test]
fn real_nix_a_large_workspaces_description_is_placed_at_once() {
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let crates = helpers.join("../crates").canonicalize().unwrap();
    let system = NixCli.system().unwrap();
    let (cache, state, flake) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let krate = flake.path().join("crate");
    fs::create_dir_all(krate.join("src")).unwrap();
    fs::create_dir_all(krate.join("tests")).unwrap();
    fs::write(krate.join("src/lib.rs"), "#[test]\nfn it_is_built() {}\n").unwrap();
    fs::write(krate.join("tests/apart.rs"), "#[test]\nfn it_is_built_too() {}\n").unwrap();
    fs::write(krate.join("never.rs"), "fn main() {}\n").unwrap();
    // What must come through as it was: quotes, a backslash, letters that are not ASCII.
    let kept = r#"it says "é" and C:\temp"#;
    let mut manifest = format!(
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\ndescription = '{kept}'\n\n\
         [features]\nnever = []\n\n[package.metadata.sample]\nfiller = \"{}\"\n",
        "x".repeat(3_000_000)
    );
    for example in 0..1_500 {
        manifest.push_str(&format!(
            "\n[[example]]\nname = \"e{example}\"\npath = \"never.rs\"\nrequired-features = [\"never\"]\n"
        ));
    }
    fs::write(krate.join("Cargo.toml"), manifest).unwrap();
    fs::write(
        krate.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"sample\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  inputs.provable = {{ url = "path:{helpers}"; flake = false; }};
  inputs.crates = {{ url = "path:{crates}"; flake = false; }};
  outputs = {{ self, nixpkgs, provable, crates }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      plib = import "${{provable}}/lib.nix" {{ lib = nixpkgs.lib; crates = "${{crates}}"; }};
      shell = pkgs.mkShell {{
        packages = [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy pkgs.cargo-nextest ];
      }};
    in {{
      provable.checks.{system:?} = plib.cargo {{
        inherit pkgs shell;
        src = ./crate;
      }};
    }};
}}
"#,
            nixpkgs_input = nixpkgs_input(flake.path()),
            helpers = helpers.display(),
            crates = crates.display()
        ),
    )
    .unwrap();
    run_in(flake.path(), "nix", &["flake", "lock"]);
    let report = check(
        &NixCli,
        &Options {
            flake: flake.path().into(),
            only: vec!["compile".into(), "tests".into()],
            cache: CacheConfig {
                root: cache.path().into(),
                budget: None,
                slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
            },
            ..plain_options(state.path())
        },
    )
    .unwrap();
    // Each binary's own test ran from what was laid out, so nextest read it.
    assert!(report.all_passed(), "{report:#?}");
    for (binary, test) in [("sample", "it_is_built"), ("sample.apart", "it_is_built_too")] {
        let events = fs::read_to_string(report.run_dir.join(format!("events/tests.{binary}.jsonl"))).unwrap();
        let ran: Vec<serde_json::Value> = events
            .lines()
            .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap()["event"].clone())
            .filter(|event| event["kind"] == "test")
            .collect();
        assert!(
            ran.len() == 1
                && ran[0]["outcome"] == "passed"
                && ran[0]["name"]
                    .as_str()
                    .unwrap()
                    .rsplit(['$', ':'])
                    .next()
                    .is_some_and(|name| name == test),
            "{binary}: {events}"
        );
    }
    let compile = &report.outcomes.iter().find(|o| o.name == "compile").unwrap().record;
    let outputs = Path::new(compile.output["outputs"]["path"].as_str().unwrap());
    let mut items = 0;
    for item in fs::read_dir(outputs).unwrap() {
        let item = item.unwrap().path();
        items += 1;
        for file in ["cargo.json", "binaries.json"] {
            let said = fs::read_to_string(item.join(file)).unwrap();
            assert!(
                !said.contains(cache.path().file_name().unwrap().to_str().unwrap()),
                "{file} names the slot"
            );
            serde_json::from_str::<serde_json::Value>(&said).unwrap();
        }
        let cargo: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(item.join("cargo.json")).unwrap()).unwrap();
        assert_eq!(cargo["workspace_root"], "/provable/source");
        assert_eq!(cargo["target_directory"], "/provable/target");
        let package = &cargo["packages"][0];
        assert_eq!(package["description"], kept);
        // Of its targets, only what others link: no test run reads the 1,500 examples.
        let targets: Vec<&str> = package["targets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|target| target["src_path"].as_str().unwrap())
            .collect();
        assert_eq!(targets, ["/provable/source/src/lib.rs"]);
        let binaries: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(item.join("binaries.json")).unwrap()).unwrap();
        assert_eq!(binaries["rust-binaries"].as_object().unwrap().len(), 1);
    }
    assert_eq!(items, 2);
    // Building takes seconds. Replacing in a shell copied the whole text for each time the
    // slot was named: minutes for each binary.
    let command = compile.output["phases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|phase| phase["phase"] == "command")
        .unwrap_or_else(|| panic!("{:#?}", compile.output["phases"]));
    let seconds = command["seconds"].as_f64().unwrap();
    eprintln!("compile's command took {seconds} s");
    assert!(seconds < 60.0, "{seconds} s");
}

/// Real Nix: a Cargo workspace's test binary is of its source alone, not of how it was built
/// before or where. A comment reworded since the last build compiles the same binary, so its
/// tests are not run again; and a second checkout of the same source, built in a slot of its
/// own, makes the same binary and so gives its tests the same keys.
#[test]
fn real_nix_a_cargo_test_binary_is_of_its_source_alone() {
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let crates = helpers.join("../crates").canonicalize().unwrap();
    let system = NixCli.system().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let lib_rs = |said: &str| {
        format!(
            "/// {said}\npub fn answer() -> u32 {{\n    positive(42)\n}}\n\n\
             include!(concat!(env!(\"OUT_DIR\"), \"/made.rs\"));\n\n\
             #[test]\nfn it_answers() {{\n    assert_eq!(answer(), 42);\n}}\n"
        )
    };
    // A project at `dir`: the crate, and the data its tests read apart from it, so that a
    // change to the crate alone keys its tests by the binary only. Part of the crate is
    // written by its build script into the target folder, in the slot, and rustc is given
    // that file by its whole path: its panic's location is in the binary. Its configuration
    // gives rustc flags for its target, which Cargo takes in place of `build.rustflags`.
    // And a second crate takes its folder in as text when it compiles, which no remap
    // reaches: its binary is of its checkout, and said to be.
    let project = |dir: &Path| {
        let krate = dir.join("crate");
        fs::create_dir_all(krate.join("src")).unwrap();
        fs::create_dir_all(krate.join(".cargo")).unwrap();
        fs::write(
            krate.join(".cargo/config.toml"),
            "[target.'cfg(all())']\nrustflags = [\"-C\", \"overflow-checks=on\"]\n",
        )
        .unwrap();
        fs::create_dir_all(krate.join("anchored/src")).unwrap();
        fs::write(
            krate.join("anchored/Cargo.toml"),
            "[package]\nname = \"anchored\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        fs::write(
            krate.join("anchored/src/lib.rs"),
            "#[test]\nfn it_knows_where_it_was_built() {\n    \
             assert!(env!(\"CARGO_MANIFEST_DIR\").ends_with(\"anchored\"));\n}\n",
        )
        .unwrap();
        let manifest = "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                        [workspace]\nmembers = [\"anchored\"]\n";
        fs::write(krate.join("Cargo.toml"), manifest).unwrap();
        fs::create_dir_all(dir.join("data/anchored")).unwrap();
        fs::copy(krate.join("anchored/Cargo.toml"), dir.join("data/anchored/Cargo.toml")).unwrap();
        fs::write(
            krate.join("build.rs"),
            "fn main() {\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(\n        \
             format!(\"{out}/made.rs\"),\n        \
             \"pub fn positive(n: u32) -> u32 { assert!(n > 0, \\\"not positive\\\"); n }\\n\",\n    )\n    \
             .unwrap();\n}\n",
        )
        .unwrap();
        fs::write(
            krate.join("Cargo.lock"),
            "version = 4\n\n[[package]]\nname = \"anchored\"\nversion = \"0.1.0\"\n\n\
             [[package]]\nname = \"sample\"\nversion = \"0.1.0\"\n",
        )
        .unwrap();
        fs::write(krate.join("src/lib.rs"), lib_rs("The answer.")).unwrap();
        fs::write(dir.join("data/Cargo.toml"), manifest).unwrap();
        fs::write(
            dir.join("flake.nix"),
            format!(
                r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  inputs.provable = {{ url = "path:{helpers}"; flake = false; }};
  inputs.crates = {{ url = "path:{crates}"; flake = false; }};
  outputs = {{ self, nixpkgs, provable, crates }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      plib = import "${{provable}}/lib.nix" {{ lib = nixpkgs.lib; crates = "${{crates}}"; }};
      shell = pkgs.mkShell {{
        packages = [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy pkgs.cargo-nextest ];
      }};
    in {{
      provable.checks.{system:?} = plib.cargo {{
        inherit pkgs shell;
        src = ./crate;
        data = ./data;
      }};
    }};
}}
"#,
                nixpkgs_input = nixpkgs_input(dir),
                helpers = helpers.display(),
                crates = crates.display()
            ),
        )
        .unwrap();
        run_in(dir, "nix", &["flake", "lock"]);
    };
    let (one, two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (state_one, state_two) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let options = |flake: &Path, state: &Path| Options {
        flake: flake.into(),
        only: vec!["compile".into(), "tests".into()],
        cache: CacheConfig {
            root: cache.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        ..plain_options(state)
    };
    let step = |report: &crate::report::Report, name: &str| {
        report
            .outcomes
            .iter()
            .find(|o| o.name == name)
            .unwrap_or_else(|| panic!("no {name}: {report:#?}"))
            .record
            .clone()
    };
    project(one.path());
    let first = check(&NixCli, &options(one.path(), state_one.path())).unwrap();
    assert!(first.all_passed(), "{first:#?}");
    let tests = step(&first, "tests.sample");
    assert_eq!(tests.state, State::Succeeded);

    // The comment reworded: compiled again, in the same slot, to the same binary.
    fs::write(one.path().join("crate/src/lib.rs"), lib_rs("The answer, said again.")).unwrap();
    let reworded = check(&NixCli, &options(one.path(), state_one.path())).unwrap();
    assert_eq!(step(&reworded, "compile").state, State::Succeeded, "{reworded:#?}");
    let again = step(&reworded, "tests.sample");
    assert_eq!(again.state, State::Reused, "{reworded:#?}");
    assert_eq!(again.key, tests.key);

    // Another checkout of the first source, in a slot of its own: the same keys.
    project(two.path());
    let elsewhere = check(&NixCli, &options(two.path(), state_two.path())).unwrap();
    assert!(elsewhere.all_passed(), "{elsewhere:#?}");
    let slots = fs::read_dir(cache.path())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("workspace-")
        })
        .count();
    assert_eq!(slots, 2);
    assert_eq!(step(&elsewhere, "tests.sample").key, tests.key, "{elsewhere:#?}");

    // The crate that took its folder in as text: other keys in the other checkout, and its
    // binary, and no other, said by `compile` to name its slot.
    assert_ne!(
        step(&elsewhere, "tests.anchored").key,
        step(&first, "tests.anchored").key
    );
    let named: Vec<serde_json::Value> = fs::read_to_string(first.run_dir.join("events/compile.jsonl"))
        .unwrap()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .map(|sent| sent["event"].clone())
        .filter(|event| event["kind"] == "names_slot")
        .collect();
    assert_eq!(named.len(), 1, "{named:?}");
    assert_eq!(named[0]["binary"], "anchored", "{named:?}");
    let log = fs::read_to_string(first.run_dir.join("logs/compile.log")).unwrap();
    assert!(log.contains("test binary anchored names"), "{log}");

    // The other crate gains a program and an example, and says more of itself: the first
    // needs none of it, so its binary and what is said of it are the same, and its tests are
    // not run again.
    let anchored = two.path().join("crate/anchored");
    for made in ["src/bin/shown.rs", "examples/tried.rs"] {
        fs::create_dir_all(anchored.join(made).parent().unwrap()).unwrap();
        fs::write(anchored.join(made), "fn main() {}\n").unwrap();
    }
    fs::write(
        anchored.join("Cargo.toml"),
        "[package]\nname = \"anchored\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         description = \"said now\"\n\n[features]\nmore = []\n",
    )
    .unwrap();
    let grown = check(&NixCli, &options(two.path(), state_two.path())).unwrap();
    assert!(grown.all_passed(), "{grown:#?}");
    assert_eq!(step(&grown, "compile").state, State::Succeeded, "{grown:#?}");
    assert_eq!(step(&grown, "tests.sample").state, State::Reused, "{grown:#?}");
    assert_ne!(
        step(&grown, "tests.anchored").key,
        step(&elsewhere, "tests.anchored").key
    );

    // A crate that nothing here needs joins the workspace. Every binary there was is as it
    // was, so only the new one's tests run.
    let joins = |dependencies: &str| {
        let krate = two.path().join("crate");
        fs::create_dir_all(krate.join("joined/src")).unwrap();
        fs::write(krate.join("joined/src/lib.rs"), "#[test]\nfn it_joined() {}\n").unwrap();
        fs::write(
            krate.join("joined/Cargo.toml"),
            format!(
                "[package]\nname = \"joined\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
                 [dependencies]\n{dependencies}"
            ),
        )
        .unwrap();
        let manifest = fs::read_to_string(one.path().join("crate/Cargo.toml")).unwrap();
        fs::write(
            krate.join("Cargo.toml"),
            manifest.replace("[\"anchored\"]", "[\"anchored\", \"joined\"]"),
        )
        .unwrap();
        let needs = match dependencies {
            "" => "",
            _ => "dependencies = [\n \"anchored\",\n]\n",
        };
        fs::write(
            krate.join("Cargo.lock"),
            format!(
                "version = 4\n\n[[package]]\nname = \"anchored\"\nversion = \"0.1.0\"\n\n\
                 [[package]]\nname = \"joined\"\nversion = \"0.1.0\"\n{needs}\n\
                 [[package]]\nname = \"sample\"\nversion = \"0.1.0\"\n"
            ),
        )
        .unwrap();
        let report = check(&NixCli, &options(two.path(), state_two.path())).unwrap();
        assert!(report.all_passed(), "{report:#?}");
        ["compile", "tests.sample", "tests.anchored", "tests.joined"].map(|name| step(&report, name).state)
    };
    let (ran, reused) = (State::Succeeded, State::Reused);
    assert_eq!(joins(""), [ran, reused, reused, ran]);
    // It then turns on a feature of a crate that was there. Cargo builds that crate with the
    // feature for the whole workspace, so its tests run again, and the other's still do not.
    let feature = "anchored = { path = \"../anchored\", features = [\"more\"] }\n";
    assert_eq!(joins(feature), [ran, reused, ran, ran],);
}

/// Real Nix, tests set apart (`apart`): each family has a step for each binary that holds
/// tests of it, and for no other, and `members` reaches a binary in whichever families it is;
/// an entry that gives nothing may name a binary that is in none.
/// A filter is over the whole workspace, so it may name a crate that a binary does not need.
/// A family whose filter matches nothing fails and says so. Where every test is set apart,
/// `tests` still has its binaries and passes, running none of their tests.
#[test]
fn real_nix_tests_set_apart_run_only_the_binaries_that_hold_them() {
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let krate = project.path().join("crate");
    fs::create_dir_all(krate.join("src")).unwrap();
    fs::create_dir_all(krate.join("tests")).unwrap();
    fs::create_dir_all(krate.join("other/src")).unwrap();
    let write = |file: &str, text: &str| fs::write(krate.join(file), text).unwrap();
    write(
        "Cargo.toml",
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
         [workspace]\nmembers = [\"other\"]\n",
    );
    write(
        "other/Cargo.toml",
        "[package]\nname = \"other\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(
        "Cargo.lock",
        "version = 4\n\n[[package]]\nname = \"other\"\nversion = \"0.1.0\"\n\n\
         [[package]]\nname = \"sample\"\nversion = \"0.1.0\"\n",
    );
    let test = |name: &str, body: &str| format!("#[test]\nfn {name}() {{\n    {body}\n}}\n");
    // A crate no other needs, whose tests are a family named by it.
    write("other/src/lib.rs", &test("quick", ""));
    let has = |name: &str| format!("assert_eq!(std::env::var(\"{name}\").unwrap(), \"set\");");
    // Tests of both families, of `tests` alone and of `slow` alone; and two binaries with no
    // test to run: one that has none, and one whose only test is ignored.
    write(
        "src/lib.rs",
        &(test("quick", &has("BOTH")) + "\n" + &test("slow_one", &has("BOTH"))),
    );
    write("src/main.rs", "fn main() {}\n");
    write("tests/only_quick.rs", &test("quick", ""));
    write("tests/only_slow.rs", &test("slow_one", &has("SLOW_ONLY")));
    write(
        "tests/only_ignored.rs",
        "#[test]\n#[ignore]\nfn ignored() {\n    panic!();\n}\n",
    );
    let system = NixCli.system().unwrap();
    fs::write(
        project.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs}";
  inputs.provable = {{ url = "path:{helpers}"; flake = false; }};
  outputs = {{ self, nixpkgs, provable }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      plib = import "${{provable}}/lib.nix" {{ lib = nixpkgs.lib; }};
    in {{
      provable.checks.{system:?} = plib.cargo {{
        inherit pkgs;
        shell = pkgs.mkShell {{
          packages = [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy pkgs.cargo-nextest ];
        }};
        src = ./crate;
        members.sample.env.BOTH = "set";
        members."sample.only_slow".env.SLOW_ONLY = "set";
        members."sample.only_ignored".env = {{ }};
        apart.slow = "test(/slow_/)";
        apart.none = "test(/no_test_is_named_this/)";
        apart.other = "package(other)";
      }};
    }};
}}
"#,
            nixpkgs = nixpkgs_input(project.path()),
            helpers = helpers.display(),
        ),
    )
    .unwrap();
    run_in(project.path(), "nix", &["flake", "lock"]);
    let run = |only: &[&str]| {
        let options = Options {
            flake: project.path().into(),
            only: only.iter().map(|name| (*name).to_owned()).collect(),
            cache: cache_in(cache.path()),
            ..plain_options(state.path())
        };
        let report = check(&NixCli, &options).unwrap();
        let mut ended = states(&report);
        ended.retain(|(name, _)| name.starts_with("tests"));
        ended.sort_by(|a, b| a.0.cmp(&b.0));
        (ended, report)
    };
    let passed = |name: &str| (name.to_owned(), State::Succeeded);
    // Whether the step ran a test of that name, by what nextest said of it.
    let has_run = |report: &crate::report::Report, step: &str, test: &str| {
        let log = fs::read_to_string(report.run_dir.join(format!("logs/{step}.log"))).unwrap();
        log.lines().any(|line| line.contains("PASS") && line.ends_with(test))
    };

    let (ended, report) = run(&["tests", "tests-slow", "tests-other"]);
    let expected = [
        passed("tests-other.other"),
        passed("tests-slow.sample"),
        passed("tests-slow.sample.only_slow"),
        passed("tests.sample"),
        passed("tests.sample.only_quick"),
    ];
    assert_eq!(ended, expected, "{report:#?}");
    assert!(has_run(&report, "tests.sample", "quick") && !has_run(&report, "tests.sample", "slow_one"));
    assert!(has_run(&report, "tests-slow.sample", "slow_one") && !has_run(&report, "tests-slow.sample", "quick"));
    assert!(has_run(&report, "tests-other.other", "quick"));

    let (ended, report) = run(&["tests-none"]);
    assert_eq!(ended, [("tests-none".to_owned(), State::Failed)]);
    let failed = report.outcomes.iter().find(|ran| ran.name == "tests-none").unwrap();
    assert_eq!(failed.record.cause.as_ref().unwrap().code, "no_items");

    write("src/lib.rs", &test("slow_one", &has("BOTH")));
    fs::remove_file(krate.join("tests/only_quick.rs")).unwrap();
    let (ended, report) = run(&["tests", "tests-slow"]);
    assert!(ended.iter().all(|(_, state)| *state == State::Succeeded), "{report:#?}");
    assert!(ended.contains(&passed("tests.sample")), "{ended:?}");
    assert!(!has_run(&report, "tests.sample", "slow_one"));
    assert_eq!(
        ended.iter().filter(|(name, _)| name.starts_with("tests-slow.")).count(),
        2
    );
}

/// Real Nix, provable used by another project: a tiny Rust crate's flake takes provable's
/// Nix helpers as an input and declares its checks with `lib.cargo`; provable compiles and
/// tests it, the tests finding what the compile built. `lib.check` refuses a misspelt
/// attribute where it is written.
#[test]
fn real_nix_another_project_declares_its_checks_with_provables_lib() {
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let project = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let krate = project.path().join("crate");
    fs::create_dir_all(krate.join("src")).unwrap();
    fs::write(
        krate.join("Cargo.toml"),
        "[package]\nname = \"sample\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        krate.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"sample\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    fs::write(
        krate.join("src/lib.rs"),
        "pub fn answer() -> u32 {\n    42\n}\n\n#[test]\nfn it_answers() {\n    assert_eq!(answer(), 42);\n}\n\n#[test]\nfn it_reads_its_corpus() {\n    let corpus = std::fs::read_to_string(std::env::var(\"CORPUS\").unwrap()).unwrap();\n    assert_eq!(corpus, \"words\");\n    assert_eq!(std::env::var(\"MODE\").unwrap(), \"strict\");\n}\n\n#[test]\nfn it_is_even() {\n    assert_eq!(answer() % 2, 0);\n}\n\n#[test]\nfn slow_it_is_positive() {\n    assert!(answer() > 0);\n}\n\n#[test]\nfn noted_it_reads_its_note() {\n    let folder = std::env::var(\"CARGO_MANIFEST_DIR\").unwrap();\n    let note = std::fs::read_to_string(format!(\"{folder}/note.txt\")).unwrap();\n    assert_eq!(note, \"kept apart\\n\");\n}\n",
    )
    .unwrap();
    // What one family of tests reads when it runs, and the others do not: a folder laid
    // out as the workspace is, with the note its test reads, which the crate does not hold.
    // It holds no `Cargo.toml`, which no test reads: one there would run them all again for
    // every dependency that moves.
    let noted = project.path().join("noted");
    fs::create_dir(&noted).unwrap();
    fs::write(noted.join("note.txt"), "kept apart\n").unwrap();
    let crates = helpers.join("../crates").canonicalize().unwrap();
    let system = NixCli.system().unwrap();
    let nixpkgs_input = nixpkgs_input(project.path());
    fs::write(
        project.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  inputs.provable = {{ url = "path:{helpers}"; flake = false; }};
  inputs.crates = {{ url = "path:{crates}"; flake = false; }};
  outputs = {{ self, nixpkgs, provable, crates }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      plib = import "${{provable}}/lib.nix" {{ lib = nixpkgs.lib; crates = "${{crates}}"; }};
      shell = pkgs.mkShell {{
        packages = [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy pkgs.cargo-nextest ];
      }};
    in {{
      provable.checks.{system:?} = plib.cargo {{
        inherit pkgs shell;
        src = ./crate;
        env.MODE = "strict";
        members.sample.env.CORPUS = pkgs.writeText "corpus" "words";
        apart.slow = {{ filter = "test(/slow_/)"; gpu = true; env.SLOW = "yes"; }};
        apart.noted = {{ filter = "test(/noted_/)"; data = ./noted; }};
      }};
      misspelt = plib.check {{ command = [ "true" ]; inputs = ./crate; timout = 5; }};
      apart = (plib.cargo {{
        inherit pkgs shell;
        src = ./crate;
        apart.slow = {{ filter = "test(/slow_/)"; gpuu = true; }};
      }}).tests-slow;
      overreaching = plib.check {{
        command = [ "true" ];
        inputs = ./crate;
        each.ITEM = "compile";
        members.sample.inputs = ./crate;
      }};
    }};
}}
"#,
            helpers = helpers.display(),
            crates = crates.display()
        ),
    )
    .unwrap();
    run_in(project.path(), "nix", &["flake", "lock"]);

    let mut options = Options {
        flake: project.path().into(),
        cache: CacheConfig {
            root: cache.path().into(),
            budget: None,
            slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
        },
        ..plain_options(state.path())
    };
    let report = check(&NixCli, &options).unwrap();
    let mut ended = states(&report);
    ended.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        ended,
        [
            ("clippy".into(), State::Succeeded),
            ("compile".into(), State::Succeeded),
            ("fmt".into(), State::Succeeded),
            ("tests-noted.sample".into(), State::Succeeded),
            ("tests-slow.sample".into(), State::Succeeded),
            ("tests.sample".into(), State::Succeeded)
        ],
        "{report:#?}"
    );
    // The tests set apart (`apart`) ran in a check of their own, and nowhere else.
    let apart = |family: &str| -> Vec<String> {
        fs::read_to_string(report.run_dir.join(format!("events/{family}.sample.jsonl")))
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|sent| sent["event"]["kind"] == "test")
            .map(|sent| {
                format!(
                    "{} {}",
                    sent["event"]["name"].as_str().unwrap(),
                    sent["event"]["outcome"]
                )
            })
            .collect()
    };
    let slow = apart("tests-slow");
    assert!(
        slow.len() == 1 && slow[0].ends_with("slow_it_is_positive \"passed\""),
        "{slow:?}"
    );
    // A family given its own `data` ran in a copy of that and not of the workspace's: its
    // test read the note only that folder holds, and the step's inputs are that folder.
    let noted_family = apart("tests-noted");
    assert!(
        noted_family.len() == 1 && noted_family[0].ends_with("noted_it_reads_its_note \"passed\""),
        "{noted_family:?}"
    );
    let spec_inputs = |name: &str| -> String {
        NixCli
            .checks(project.path(), &system)
            .unwrap()
            .into_iter()
            .find(|spec| spec.name == name)
            .unwrap()
            .inputs
    };
    assert!(Path::new(&spec_inputs("tests-noted")).join("note.txt").is_file());
    assert!(!Path::new(&spec_inputs("tests")).join("note.txt").exists());
    assert_ne!(spec_inputs("tests-noted"), spec_inputs("tests-slow"));
    // A family that says it uses the graphics processor declares it, and no other does.
    let declares_gpu: Vec<String> = NixCli
        .checks(project.path(), &system)
        .unwrap()
        .into_iter()
        .filter(|spec| spec.gpu)
        .map(|spec| spec.name)
        .collect();
    assert_eq!(declares_gpu, ["tests-slow"]);
    // One slot, shared by clippy and compile; the tests ran the binary compile made.
    let slots: Vec<_> = fs::read_dir(cache.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.starts_with("workspace-"))
        .collect();
    assert_eq!(slots.len(), 1, "{slots:?}");
    let log = fs::read_to_string(report.run_dir.join("logs/tests.sample.log")).unwrap();
    assert!(log.contains("it_answers"), "{log}");
    // Each test's end is an event, named as nextest names it.
    let ended = |run: &Path| -> Vec<String> {
        fs::read_to_string(run.join("events/tests.sample.jsonl"))
            .unwrap()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .filter(|sent| sent["event"]["kind"] == "test")
            .map(|sent| sent["event"]["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let names = ended(&report.run_dir);
    assert_eq!(names.len(), 3, "{names:?}");
    // The dataset one binary reads is declared for it alone, by the variable its test reads:
    // it is that member's to build, and no part of what the whole family needs.
    let declared = NixCli.checks(project.path(), &system).unwrap();
    let of = |name: &str| declared.iter().find(|spec| spec.name == name).unwrap();
    let family = of("tests");
    let own = &family.members["sample"];
    assert!(own.env["CORPUS"].ends_with("-corpus"), "{own:?}");
    assert!(own.realise.iter().any(|drv| drv.contains("-corpus.drv")), "{own:?}");
    assert!(!family.realise.iter().any(|drv| drv.contains("-corpus")), "{family:?}");
    assert_eq!(family.env, [("MODE".to_owned(), "strict".to_owned())].into());
    assert_eq!(of("tests-slow").env["SLOW"], "yes");
    assert!(of("compile").env.is_empty());
    // And it is held from collection for that member.
    let step = report.outcomes.iter().find(|o| o.name == "tests.sample").unwrap();
    let holding = crate::roots::check_root(cache.path(), &project.path().canonicalize().unwrap(), &step.name);
    let held: Vec<PathBuf> = fs::read_dir(&holding)
        .unwrap()
        .filter_map(|link| fs::read_link(link.unwrap().path()).ok())
        .collect();
    assert_eq!(held, [PathBuf::from(&own.env["CORPUS"])], "{}", holding.display());
    // Told to run one of them (`selectTests`), it runs that one alone, under a key of its own.
    let one = names.iter().find(|n| n.ends_with("it_answers")).unwrap().clone();
    options.select = [("tests.sample".to_owned(), vec![one.clone()])].into();
    options.only = vec!["tests.sample".into()];
    let selected = check(&NixCli, &options).unwrap();
    let step = selected.outcomes.iter().find(|o| o.name == "tests.sample").unwrap();
    assert_eq!(step.record.state, State::Succeeded, "{selected:#?}");
    assert_eq!(step.record.output["selected"], serde_json::json!([one.clone()]));
    assert_eq!(ended(&selected.run_dir), [one]);

    // A member declares variables and nothing else: what provable would read past is refused.
    for (check, said) in [
        ("misspelt", "unknown attribute timout"),
        ("apart", "apart.slow has the unknown attribute gpuu"),
        ("overreaching", "a member declares nothing else"),
    ] {
        let refused = nix_in(
            project.path(),
            &[
                "eval",
                "--raw",
                &format!("{}#{check}.command", project.path().display()),
            ],
        );
        let error = String::from_utf8_lossy(&refused.stderr);
        assert!(!refused.status.success() && error.contains(said), "{error}");
    }
}

/// The version of Rust that the library at `library` gives every project.
fn shared_rust(library: &Path) -> String {
    let text = fs::read_to_string(library).unwrap();
    let after = text.split("rustVersion = \"").nth(1).unwrap();
    after.split('"').next().unwrap().to_owned()
}

/// Real Nix: `lib.rust` gives provable's own version until the project's flake declares
/// another with a reason, and then that one, which provable reads from the same place. A
/// declaration it does not understand is refused, and not taken for the shared version.
#[test]
fn real_nix_a_project_has_provables_rust_until_it_says_why_not() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let library = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix/lib.nix")
        .canonicalize()
        .unwrap();
    // Stands for Rust's releases: each says which it is and what was added to it.
    let given = |declared: &str| {
        crate::nix::asked(&[
            "--extra-experimental-features",
            "nix-command",
            "eval",
            "--impure",
            "--json",
            "--expr",
            &format!(
                r#"let
                  lib = import {nixpkgs}/lib;
                  release = version: {{ default.override = added: added // {{ inherit version; }}; }};
                  plib = import {library} {{
                    inherit lib;
                    rustBin = _: {{ stable = lib.genAttrs [ "1.99.0" "{shared}" ] release; }};
                  }};
                in plib.rust {{
                  self.provable = {{ {declared} }};
                  pkgs = {{ }};
                  targets = [ "aarch64-apple-ios" ];
                }}"#,
                library = library.display(),
                shared = shared_rust(&library)
            ),
        ])
    };
    let read = |said: String| serde_json::from_str::<serde_json::Value>(&said).unwrap();
    let ours = read(given("").unwrap());
    assert_eq!(ours["version"], shared_rust(&library));
    assert_eq!(ours["targets"], serde_json::json!(["aarch64-apple-ios"]));

    let declared = r#"differs.rust = { version = "1.99.0"; why = "a later one miscompiles the parser"; };"#;
    assert_eq!(read(given(declared).unwrap())["version"], "1.99.0");
    let project = tempfile::tempdir().unwrap();
    let flake = |declared: &str| {
        let text = format!("{{ outputs = {{ self }}: {{ provable = {{ {declared} }}; }}; }}\n");
        fs::write(project.path().join("flake.nix"), text).unwrap();
        NixCli.differs(&format!("path:{}", project.path().canonicalize().unwrap().display()))
    };
    let differs = flake(declared).unwrap();
    assert_eq!(
        (differs["rust"].version.as_str(), differs["rust"].why.as_str()),
        ("1.99.0", "a later one miscompiles the parser")
    );
    assert_eq!(flake("").unwrap(), Default::default());

    for (declared, why) in [
        (r#"differs.rust = { version = "1.99.0"; };"#, "both are needed"),
        (
            r#"differs.rust = { version = "1.99.0"; why = ""; };"#,
            "both are needed",
        ),
        (
            r#"differs.rust = { version = "1.2.0"; why = "old"; };"#,
            "no stable Rust 1.2.0",
        ),
        (
            r#"differs.rsut = { version = "1.99.0"; why = "a slip"; };"#,
            "gives no rsut",
        ),
    ] {
        let refused = given(declared).unwrap_err();
        assert!(refused.contains(why), "{declared}: {refused}");
    }
}

/// Real Nix: the check `lib.xcode` declares writes the version of the Xcode that is chosen to
/// the file the project names, and fails where the chosen tools are not an Xcode's.
#[test]
fn real_nix_the_xcode_check_writes_which_xcode_is_chosen() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let helpers = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../nix")
        .canonicalize()
        .unwrap();
    let all = tempfile::tempdir().unwrap();
    let all_path = all.path().canonicalize().unwrap();
    let project = all_path.join("project");
    fs::create_dir(&project).unwrap();
    // The file is not there yet: the check can still be evaluated, and writes the first one.
    let expression = format!(
        "let pkgs = import {nixpkgs} {{ }}; plib = import {}/lib.nix {{ inherit (pkgs) lib; }}; \
         check = plib.xcode {{ inherit pkgs; root = {}; file = \"app/xcode version\"; }}; \
         in builtins.seq \"${{check.inputs}}\" (builtins.head check.command)",
        helpers.display(),
        project.display()
    );
    let built = nix_in(
        &helpers,
        &[
            "build",
            "--impure",
            "--no-link",
            "--print-out-paths",
            "--expr",
            &expression,
        ],
    );
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    let program = String::from_utf8(built.stdout).unwrap();
    let run = |developer: &Path, generated: &Path| {
        std::process::Command::new(program.trim())
            .env("DEVELOPER_DIR", developer)
            .env("GENERATED", generated)
            .output()
            .unwrap()
    };

    let developer = all_path.join("An Xcode.app/Contents/Developer");
    fs::create_dir_all(&developer).unwrap();
    let generated = all_path.join("generated");
    fs::create_dir(&generated).unwrap();
    let refused = run(&developer, &generated);
    let said = String::from_utf8_lossy(&refused.stderr);
    assert!(
        !refused.status.success() && said.contains("is not in an Xcode"),
        "{said}"
    );

    let about = "<plist version=\"1.0\">\n<dict>\n\t<key>BuildVersion</key>\n\t<string>2</string>\n\
                 \t<key>CFBundleShortVersionString</key>\n\t<string>27.3</string>\n\
                 \t<key>ProductBuildVersion</key>\n\t<string>27C47</string>\n</dict>\n</plist>\n";
    fs::write(developer.join("../version.plist"), about).unwrap();
    let wrote = run(&developer, &generated);
    assert!(wrote.status.success(), "{}", String::from_utf8_lossy(&wrote.stderr));
    assert_eq!(
        fs::read_to_string(generated.join("app/xcode version")).unwrap(),
        "Xcode 27.3 (27C47)\n"
    );
}

/// Real Nix: a project made from provable's cargo template is checked, committed and admitted
/// by the gate from its first commit. Its `provable` input is a local stand-in for a published
/// provable: the real Nix helpers and a placeholder package, which the checks never build.
#[test]
fn real_nix_a_project_from_the_template_is_checked_and_admitted() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let repository =
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
            .join("../..")
            .canonicalize()
            .unwrap();
    let system = NixCli.system().unwrap();

    let stand_in = tempfile::tempdir().unwrap();
    fs::create_dir(stand_in.path().join("nix")).unwrap();
    for file in ["nix/check.nix", "nix/lib.nix"] {
        fs::copy(repository.join(file), stand_in.path().join(file)).unwrap();
    }
    let nixpkgs_input = nixpkgs_input(stand_in.path());
    let shared = shared_rust(&repository.join("nix/lib.nix"));
    fs::write(
        stand_in.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  outputs = {{ self, nixpkgs }}: {{
    lib = import ./nix/lib.nix {{
      lib = nixpkgs.lib;
      # nixpkgs' own Rust stands for every release.
      rustBin = pkgs: {{
        stable = nixpkgs.lib.genAttrs [ "{shared}" ] (_: {{
          default.override = _: pkgs.symlinkJoin {{
            name = "rust";
            paths = [ pkgs.cargo pkgs.rustc pkgs.rustfmt pkgs.clippy ];
          }};
        }});
      }};
    }};
    packages.{system:?}.provable = builtins.derivation {{
      name = "provable-stand-in"; system = {system:?}; builder = "builtin:buildenv";
      derivations = [ ]; manifest = builtins.toFile "manifest" "";
    }};
  }};
}}
"#
        ),
    )
    .unwrap();
    run_in(stand_in.path(), "nix", &["flake", "lock"]);

    let project = tempfile::tempdir().unwrap();
    copy_tree(&repository.join("templates/cargo"), project.path());
    let flake = fs::read_to_string(project.path().join("flake.nix")).unwrap();
    let flake = flake
        .replace(
            r#"provable.url = "github:breathe/provable";"#,
            &format!(r#"provable.url = "path:{}";"#, stand_in.path().display()),
        )
        .replace("mainSystems = systems;", &format!("mainSystems = [ {system:?} ];"));
    fs::write(project.path().join("flake.nix"), flake).unwrap();
    let hook = fs::read_to_string(project.path().join(".claude/settings.json")).unwrap();
    assert!(hook.contains("provable#provable -- shell-env"), "{hook}");

    let git = |args: &[&str]| run_in(project.path(), "git", args);
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    run_in(
        project.path(),
        "nix",
        &[
            "flake",
            "lock",
            "--override-input",
            "nixpkgs",
            &format!("path:{nixpkgs}"),
        ],
    );
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let checked = check(
        &NixCli,
        &Options {
            flake: project.path().into(),
            cache: CacheConfig {
                root: cache.path().into(),
                budget: None,
                slot_limit: crate::cache::DEFAULT_SLOT_LIMIT,
            },
            ..plain_options(state.path())
        },
    )
    .unwrap();
    assert_eq!(
        states(&checked),
        [
            ("clippy".into(), State::Succeeded),
            ("compile".into(), State::Succeeded),
            ("fmt".into(), State::Succeeded),
            ("tests.example".into(), State::Succeeded)
        ],
        "{checked:#?}"
    );
    git(&["add", "-A"]);
    git(&[
        "-c",
        "user.name=test",
        "-c",
        "user.email=test@example.invalid",
        "commit",
        "-qm",
        "from the template",
    ]);
    let gated = crate::gate::gate(&NixCli, &plain_gate_options(project.path(), state.path())).unwrap();
    assert!(gated.admission.admitted, "{:#?}", gated.admission);
}

/// Real Nix: examples/reuse does what its page says. Each change runs the checks that read
/// it and no others. Rewritten commits can combine passes across trees, even after outputs
/// are gone. A missing pass still blocks admission.
#[test]
fn real_nix_the_reuse_example_does_what_its_page_says() {
    use crate::check::check_required;
    use crate::subject::Of;
    let example = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../../examples/reuse");
    let repo = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    copy_tree(&example, repo.path());
    let write = |name: &str, text: &str| fs::write(repo.path().join(name), text).unwrap();
    let git = |args: &[&str]| run_in(repo.path(), "git", args).trim().to_owned();
    git(&["init", "-q"]);
    git(&["config", "user.name", "test"]);
    git(&["config", "user.email", "test@example.invalid"]);
    git(&["config", "commit.gpgSign", "false"]);
    // The example's target for a system is named for it.
    let target = NixCli.system().unwrap();
    let prove = |of: Of, only: &[&str]| {
        let options = Options {
            flake: repo.path().into(),
            only: only.iter().map(|name| (*name).to_owned()).collect(),
            cache: cache_in(cache.path()),
            of,
            ..plain_options(state.path())
        };
        // As `prove --target` runs what a target requires, when checks are given.
        match only {
            [] => check(&NixCli, &options),
            _ => check_required(&NixCli, &options, &[], None),
        }
        .unwrap()
    };
    let ended = |report: &crate::report::Report| -> Vec<State> {
        let names: Vec<_> = report.outcomes.iter().map(|outcome| outcome.name.as_str()).collect();
        assert_eq!(names, ["render", "verify.a", "verify.b"]);
        report.outcomes.iter().map(|outcome| outcome.record.state).collect()
    };
    let keys = |report: &crate::report::Report| -> Vec<Option<String>> {
        report
            .outcomes
            .iter()
            .map(|outcome| outcome.record.key.clone())
            .collect()
    };
    let gate = |commit: &str| {
        let options = crate::gate::GateOptions {
            target: target.clone(),
            commit: Some(commit.into()),
            publish: false,
            ..plain_gate_options(repo.path(), state.path())
        };
        crate::gate::gate(&NixCli, &options).unwrap().admission
    };

    // The page's table, a row at a time. The new first line is unique to this run, so what
    // is rendered from it is in no store before it.
    use State::{Failed, Reused, Succeeded};
    let green = format!("green {:?} {}\n", std::time::SystemTime::now(), std::process::id());
    let rows: [(&str, &str, [State; 3]); 5] = [
        ("src/a", "red\n", [Succeeded, Succeeded, Succeeded]),
        ("src/a", "red\na note\n", [Succeeded, Reused, Reused]),
        ("expected/a", "red\na note\n", [Reused, Succeeded, Reused]),
        ("src/a", &green, [Succeeded, Failed, Reused]),
        ("expected/a", &green, [Reused, Succeeded, Reused]),
    ];
    let mut proven = vec![];
    for (file, text, expected) in rows {
        write(file, text);
        git(&["add", "."]);
        let report = prove(Of::Staged, &[]);
        assert_eq!(ended(&report), expected, "{file}: {report:#?}");
        // A change is committed once it passes, as the page says.
        if report.all_passed() {
            git(&["commit", "-q", "-m", file]);
            proven.push((git(&["rev-parse", "HEAD"]), keys(&report)));
        }
    }
    assert_eq!(proven.len(), 4);

    // The series again, reworded: other commits, the same trees. Each is admitted from the
    // passes the first one's checks made.
    let mut parent: Option<String> = None;
    for (commit, keys) in &proven {
        let tree = format!("{commit}^{{tree}}");
        let mut arguments = vec!["commit-tree", &tree, "-m", "reworded"];
        if let Some(parent) = &parent {
            arguments.extend(["-p", parent]);
        }
        let reworded = git(&arguments);
        assert_ne!(&reworded, commit);
        let admission = gate(&reworded);
        assert!(admission.admitted, "{admission:#?}");
        let passes: Vec<_> = admission.requirements.iter().map(|met| met.pass.clone()).collect();
        assert_eq!(&passes, keys);
        parent = Some(reworded);
    }

    // Keep only the edit to expected/a. No run saw these three keys together.
    write("src/a", "red\n");
    write("expected/a", "red\na note\n");
    git(&["commit", "-q", "-a", "-m", "keep only the expected value edit"]);
    let combined = gate(&git(&["rev-parse", "HEAD"]));
    assert!(combined.admitted, "{combined:#?}");
    let mut expected = proven[0].1.clone();
    expected[1] = proven[2].1[1].clone();
    assert!(proven.iter().all(|(_, keys)| keys != &expected));
    let passes: Vec<_> = combined.requirements.iter().map(|met| met.pass.clone()).collect();
    assert_eq!(passes, expected);

    // A new render input has no pass.
    write("src/b", "white\n");
    git(&["commit", "-q", "-a", "-m", "not proven"]);
    let refused = gate(&git(&["rev-parse", "HEAD"]));
    assert!(!refused.admitted);
    let render = refused.requirements.iter().find(|r| r.name == "render").unwrap();
    assert!(!render.met && render.pass.is_none(), "{render:#?}");

    // What the last proven commit rendered goes from the store: its passes still admit it,
    // and a run of what the target requires makes nothing again.
    let (last, _) = proven.last().unwrap();
    let held = prove(Of::Rev(last.clone()), &["render", "verify"]);
    let outputs = &held.outcomes[0].record.output["outputs"];
    let rendered = PathBuf::from(outputs["path"].as_str().unwrap());
    fs::remove_dir_all(outputs["root"].as_str().unwrap()).unwrap();
    assert_eq!(NixCli.delete(rendered.to_str().unwrap()), Ok(true));
    assert!(gate(last).admitted);
    let without = prove(Of::Rev(last.clone()), &["render", "verify"]);
    assert_eq!(ended(&without), [Reused, Reused, Reused], "{without:#?}");
    assert!(!rendered.exists());

    // A check that has to read it: rendered again, for that check alone.
    git(&["reset", "-q", "--hard", last]);
    write("expected/a", &format!("{green}another note\n"));
    let again = prove(Of::WorkingTree, &["render", "verify"]);
    assert_eq!(ended(&again), [Succeeded, Succeeded, Reused], "{again:#?}");
    assert!(rendered.exists());
    // Let go of what this test made.
    let root = again.outcomes[0].record.output["outputs"]["root"].as_str().unwrap();
    fs::remove_dir_all(root).unwrap();
}

/// provable's own build is in no check's key, so taking a new provable runs no test again
/// that sees nothing new (docs/design.md, Checks keyed by what they consume). The event
/// tools are the exception: a Cargo test's command names them by their store path. Eleven
/// lines only provable used, added to a crate of theirs, ran 84 checks of another project
/// again, graphics processor tests among them. A change to them is made here too, once it
/// is worth that.
#[test]
fn the_event_tools_change_only_when_it_is_meant() {
    let sources = [
        include_str!("../../../../nix/event_tools/Cargo.toml"),
        include_str!("../../../../nix/event_tools/Cargo.lock"),
        include_str!("../../../provable_events/Cargo.toml"),
        include_str!("../../../provable_events/src/lib.rs"),
        include_str!("../../../provable_event_tools/Cargo.toml"),
        include_str!("../../../provable_event_tools/src/lib.rs"),
        include_str!("../../../provable_event_tools/src/bin/provable-event.rs"),
        include_str!("../../../provable_event_tools/src/bin/provable-nextest-events.rs"),
        include_str!("../../../provable_event_tools/tests/programs.rs"),
    ];
    assert_eq!(
        provable_records::digest(&sources.join("\0")),
        "30225758e02fa32f",
        "the event tools changed: every Cargo test of every project that takes this runs again. If that is worth it, \
         write the new digest here; if only provable needs the change, make it in provable"
    );
}

/// The other half: those sources are all of provable that a Cargo test's command holds. An
/// edit to any other crate leaves the command, and so the key, as it was, and an edit to
/// one of the two changes it.
#[test]
fn real_nix_only_the_event_tools_of_provable_are_in_a_cargo_tests_command() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let repository =
        Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
            .join("../..")
            .canonicalize()
            .unwrap();
    let system = NixCli.system().unwrap();
    let kept = tempfile::tempdir().unwrap();
    // Nix reads no path through a symbolic link, which macOS's temporary folder is behind.
    let work = kept.path().canonicalize().unwrap();
    // provable's crates as they are, with a line more in one, and in the other.
    let crates = |name: &str, edited: Option<&str>| {
        let folder = work.join(name);
        fs::create_dir_all(folder.join("provable_cli/src")).unwrap();
        fs::write(folder.join("provable_cli/src/lib.rs"), "// Any other crate.\n").unwrap();
        for name in ["provable_events", "provable_event_tools"] {
            fs::create_dir(folder.join(name)).unwrap();
            copy_tree(&repository.join("crates").join(name), &folder.join(name));
        }
        if let Some(edited) = edited {
            let file = folder.join(edited).join("src/lib.rs");
            let text = fs::read_to_string(&file).unwrap();
            fs::write(&file, text + "\n// Another line.\n").unwrap();
        }
        folder.display().to_string()
    };
    let (as_it_is, cli, events, tools) = (
        crates("as_it_is", None),
        crates("cli", Some("provable_cli")),
        crates("events", Some("provable_events")),
        crates("tools", Some("provable_event_tools")),
    );
    let sample = work.join("sample");
    fs::create_dir(&sample).unwrap();
    fs::write(
        sample.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"sample\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    let expression = format!(
        r#"let
  pkgs = import {nixpkgs} {{ system = {system:?}; }};
  command = crates: ((import {}/nix/lib.nix {{ inherit (pkgs) lib; inherit crates; }}).cargo {{
    inherit pkgs;
    src = {};
    shell = pkgs.mkShell {{ packages = [ pkgs.cargo ]; }};
  }}).tests.command;
in map command [ {as_it_is} {cli} {events} {tools} ]"#,
        repository.display(),
        sample.display()
    );
    let said = run_in(
        &work,
        "nix",
        &[
            "--extra-experimental-features",
            "nix-command",
            "eval",
            "--impure",
            "--json",
            "--expr",
            &expression,
        ],
    );
    let commands: Vec<serde_json::Value> = serde_json::from_str(&said).unwrap();
    assert_eq!(commands[0], commands[1], "only provable's own command changed");
    assert_ne!(commands[0], commands[2]);
    assert_ne!(commands[0], commands[3]);
}

/// The event tools, and the collector, are each built as a package in a workspace of its
/// own, whose manifest says of the workspace what the repository's says: every line of it
/// but its members is a line of the repository's `Cargo.toml`, and its members are the two
/// crates the package is made of.
#[test]
fn a_packages_own_workspace_says_what_the_repositorys_does() {
    let whole = include_str!("../../../../Cargo.toml");
    let lines = |text: &'static str| -> Vec<&'static str> {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .collect()
    };
    // Its members are on one line, as the formatter writes a list that short; the
    // repository's, a longer list, are one to a line.
    let whole = lines(whole);
    for (package, text, crates) in [
        (
            "event_tools",
            include_str!("../../../../nix/event_tools/Cargo.toml"),
            ["provable_events", "provable_event_tools"],
        ),
        (
            "collector",
            include_str!("../../../../nix/collector/Cargo.toml"),
            ["provable_observe", "provable_collector"],
        ),
    ] {
        let (members, rest): (Vec<&str>, Vec<&str>) =
            lines(text).into_iter().partition(|line| line.starts_with("members"));
        for line in rest {
            assert!(
                whole.contains(&line),
                "nix/{package}/Cargo.toml says {line:?}, which Cargo.toml does not"
            );
        }
        let [one, two] = crates.map(|name| format!("\"crates/{name}\""));
        assert_eq!(members, [format!("members = [{one}, {two}]")]);
        for member in [one, two] {
            assert!(
                whole.contains(&format!("{member},").as_str()),
                "Cargo.toml has no member {member}"
            );
        }
    }
}
