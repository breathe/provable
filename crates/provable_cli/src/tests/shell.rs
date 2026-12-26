//! The shell a project's checks and sessions have (`crate::shell`).

use super::*;

/// A check with a shell runs its bare program from the shell's PATH with the shell's
/// variables, and nothing of the caller's or the build's; the shell is a key field that
/// explain names; a shellHook and a program missing from the PATH are refused before running.
#[test]
fn a_check_runs_in_its_shell_and_a_shell_hook_is_refused() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    // A shell is held by a root in the cache folder, so the folder must be writable.
    let cache_root = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let bin = store.path().join("tool/bin");
    fs::create_dir_all(&bin).unwrap();
    acts(
        &bin,
        "tool",
        &[
            // What ran says so on its own output, which is its log: a check may write nowhere
            // else but its own folders.
            "say ran",
            "is $1 arg",
            "is $GREETING hi",
            "empty $LOCAL_ONLY$buildInputs$NIX_ENFORCE_PURITY",
            // The time zone is never the shell's or the machine's. The shell names a locale,
            // which is the command's; it says nothing of OpenSSL's settings, so the command
            // has the same on every machine and none of this one's.
            "is $TZ UTC",
            "is $LC_ALL en_GB.UTF-8",
            "is $OPENSSL_CONF /dev/null",
            "is $NIX_BUILD_TOP $TMPDIR",
            "same $HOME ..",
            &format!("is $PATH {}", bin.display()),
            "write a.txt two",
            "say ok",
        ],
    );
    let shell = |n: &str| ShellRef {
        path: store.path().join(format!("shell-{n}")).to_str().unwrap().into(),
        drv: format!("shell-{n}.drv"),
    };
    let variables = [
        ("PATH", bin.to_str().unwrap()),
        ("GREETING", "hi"),
        ("HOME", "/homeless-shelter"),
        ("TZ", "Elsewhere/Zone"),
        ("LC_ALL", "en_GB.UTF-8"),
        ("NIX_BUILD_TOP", "/build"),
        ("NIX_ENFORCE_PURITY", "1"),
    ];
    let checked = |name: &str, program: &str, shell: ShellRef| Spec {
        name: name.into(),
        command: vec![program.into(), "arg".into()],
        inputs: src.to_str().unwrap().into(),
        realise: vec![],
        shell: Some(shell),
        env: Default::default(),
        cache: vec![],
        timeout: None,
        cache_slot: None,
        outputs: None,
        consumes: Default::default(),
        each: Default::default(),
        members: Default::default(),
        copies: vec![],
        needs: vec![],
        always: false,
        generates: None,
        host: false,
        network: false,
        gpu: false,
        exclusive: vec![],
        borrows: Default::default(),
        on: Default::default(),
        alone: false,
        detached: false,
        silent: false,
        not_now: None,
        summary: None,
        test_files: vec![],
        select_tests: None,
        selected: vec![],
    };
    let nix = FakeNix::new(store.path(), vec![checked("greets", "tool", shell("1"))]);
    nix.dev_envs
        .borrow_mut()
        .insert("shell-1.drv".into(), dev_env(&variables, ""));
    nix.dev_envs
        .borrow_mut()
        .insert("shell-2.drv".into(), dev_env(&variables, "\n"));
    nix.dev_envs
        .borrow_mut()
        .insert("hooked.drv".into(), dev_env(&variables, "echo hello"));
    let options = Options {
        cache: CacheConfig {
            root: cache_root.path().into(),
            ..no_cache()
        },
        ..plain_options(state.path())
    };

    let first = check(&nix, &options).unwrap();
    assert_eq!(states(&first), [("greets".into(), State::Succeeded)], "{first:#?}");
    let record = &first.outcomes[0].record;
    assert_eq!(record.processes[0].program, bin.join("tool").to_str().unwrap());
    assert_eq!(record.output["shell"], shell("1").path.as_str());
    assert_eq!(
        fs::read_to_string(src.join("a.txt")).unwrap(),
        "one",
        "the inputs are copied"
    );

    // Another shell (a whitespace-only hook is no hook) runs the check again, naming it.
    *nix.specs.borrow_mut() = vec![checked("greets", "tool", shell("2"))];
    let second = check(&nix, &options).unwrap();
    assert_eq!(states(&second), [("greets".into(), State::Succeeded)]);
    assert_eq!(second.outcomes[0].record.output["reuse_summary"], "ran: shell changed");

    // A shellHook, and a program the shell does not have, fail before anything runs.
    let nothing_ran = |report: &crate::report::Report| {
        fs::read_dir(report.run_dir.join("logs"))
            .map(|logs| {
                logs.flatten()
                    .all(|log| !fs::read_to_string(log.path()).unwrap_or_default().contains("ran"))
            })
            .unwrap_or(true)
    };
    assert!(!nothing_ran(&second), "the command's output is its log");
    let hooked = ShellRef {
        path: store.path().join("hooked").to_str().unwrap().into(),
        drv: "hooked.drv".into(),
    };
    *nix.specs.borrow_mut() = vec![
        checked("hooked", "tool", hooked),
        checked("missing", "absent", shell("1")),
    ];
    let third = check(&nix, &options).unwrap();
    let codes: Vec<_> = third
        .outcomes
        .iter()
        .map(|o| (o.record.state, o.record.cause.as_ref().unwrap().code.as_str()))
        .collect();
    assert_eq!(
        codes,
        [
            (State::Failed, "shell_hook_refused"),
            (State::Failed, "program_not_found")
        ]
    );
    assert_eq!(
        third.outcomes[0].record.cause.as_ref().unwrap().details["shell_hook"],
        "echo hello"
    );
    assert!(nothing_ran(&third), "nothing ran");

    // A shell that cannot be held from garbage collection fails the step, naming where its
    // root would have been; it is never used without its root.
    *nix.specs.borrow_mut() = vec![checked("unheld", "tool", shell("1"))];
    let unwritable = Options {
        cache: no_cache(),
        ..options
    };
    let fourth = check(&nix, &unwritable).unwrap();
    assert_eq!(states(&fourth), [("unheld".into(), State::Failed)]);
    let cause = fourth.outcomes[0].record.cause.as_ref().unwrap();
    assert_eq!(cause.code, "shell_unrooted", "{cause:#?}");
    assert!(
        cause
            .summary
            .contains("/nonexistent/provable-cache/roots/check-unheld-"),
        "{cause:#?}"
    );
    assert!(nothing_ran(&fourth), "nothing ran");
}

/// `provable shell-env` prints the shell's variables by the same rule, with PATH before the
/// caller's and the shell it came from; a later command warns when that shell is stale.
/// `provable run` prepares the check's environment and keeps the scratch folder.
#[test]
fn shell_env_exports_the_shell_and_run_reproduces_a_check() {
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    fs::write(src.join("a.txt"), "one").unwrap();
    let bin = store.path().join("bin");
    fs::create_dir(&bin).unwrap();
    // A `cat` of the shell's own, for the command the session asks to run in it.
    acts(&bin, "cat", &["take line $1", "say $line"]);
    acts(
        &bin,
        "tool",
        &["is $GREETING it's", "writable a.txt", "write ../ran ran"],
    );
    let shell = ShellRef {
        path: store.path().join("shell").to_str().unwrap().into(),
        drv: "shell.drv".into(),
    };
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            name: "unit".into(),
            command: vec!["tool".into()],
            inputs: src.to_str().unwrap().into(),
            realise: vec![],
            shell: Some(shell.clone()),
            env: Default::default(),
            cache: vec![],
            timeout: None,
            cache_slot: None,
            outputs: None,
            consumes: Default::default(),
            each: Default::default(),
            members: Default::default(),
            copies: vec![],
            needs: vec![],
            always: false,
            generates: None,
            host: false,
            network: false,
            gpu: false,
            exclusive: vec![],
            borrows: Default::default(),
            on: Default::default(),
            alone: false,
            detached: false,
            silent: false,
            not_now: None,
            summary: None,
            test_files: vec![],
            select_tests: None,
            selected: vec![],
        }],
    );
    nix.dev_envs.borrow_mut().insert(
        "shell.drv".into(),
        dev_env(
            &[("PATH", bin.to_str().unwrap()), ("GREETING", "it's"), ("HOME", "/h")],
            "",
        ),
    );
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), shell.clone());

    let cache = tempfile::tempdir().unwrap();
    let lines = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    let flake_path = flake.path().canonicalize().unwrap();
    assert_eq!(
        lines,
        format!(
            "export GREETING='it'\\''s'\nexport PATH='{}':\"$PATH\"\n\
             export NIX_BUILD_TOP=\"${{NIX_BUILD_TOP:-${{TMPDIR:-/tmp}}}}\"\n\
             export PROVABLE_SHELL='{} {}#devShells.test-system.default'\n",
            bin.display(),
            shell.path,
            flake_path.display()
        )
    );
    let from = format!("{}#devShells.test-system.default", flake_path.display());
    assert_eq!(stale_shell(&nix, Some(&format!("{} {from}", shell.path))), None);
    let warning = stale_shell(&nix, Some(&format!("/nix/store/old-shell {from}"))).unwrap();
    assert!(
        warning.contains("out of date") && warning.contains(&shell.path),
        "{warning}"
    );
    assert_eq!(stale_shell(&nix, None), None);
    assert_eq!(stale_shell(&nix, Some("no-attribute")), None);

    // A declared tool home is set to a folder of the session's own, in the shell's root. One
    // provable or the shell already sets is refused.
    *nix.homes.borrow_mut() = vec!["CARGO_HOME".into()];
    let lines = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    let home =
        crate::roots::shell_root(cache.path(), &flake_path, "devShells.test-system.default").join("homes/CARGO_HOME");
    assert!(
        lines.contains(&format!(
            "export CARGO_HOME='{}'\nexport PROVABLE_SHELL=",
            home.display()
        )),
        "{lines}"
    );
    assert!(home.is_dir());
    // `provable shell` starts a command with the same variables, over the caller's own.
    let session = crate::run::session(&nix, flake.path(), None, cache.path()).unwrap();
    assert_eq!(session.exports(), lines);
    let mut command = std::process::Command::new("/bin/sh");
    command
        .args([
            "-c",
            "echo \"$GREETING|$CARGO_HOME|$PATH|$NIX_BUILD_TOP|$KEPT|$PROVABLE_SHELL\"",
        ])
        .env_clear()
        .env("KEPT", "mine");
    session.apply(&mut command, |name| match name {
        "PATH" => Some("/caller/bin".into()),
        "TMPDIR" => Some("/caller/tmp".into()),
        _ => None,
    });
    let printed = String::from_utf8(command.output().unwrap().stdout).unwrap();
    assert_eq!(
        printed,
        format!(
            "it's|{}|{}:/caller/bin|/caller/tmp|mine|{} {from}\n",
            home.display(),
            bin.display(),
            shell.path
        )
    );
    for refused in ["HOME", "GREETING", "lower"] {
        *nix.homes.borrow_mut() = vec![refused.into()];
        let error = shell_env(&nix, flake.path(), None, cache.path()).unwrap_err();
        assert!(error.contains("provable.homes") && error.contains(refused), "{error}");
    }
    nix.homes.borrow_mut().clear();

    // A variable may name a path under the home of whoever loads the shell
    // (`provable.underHome`): the flake says the path, the session's caller the home, so a
    // shell needs no hook, and names nobody's home, to say "my configuration is there".
    nix.under_home
        .borrow_mut()
        .insert("TOOL_CONFIG".into(), ".config/tool".into());
    let lines = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    assert!(
        lines.contains("export TOOL_CONFIG=\"$HOME\"/'.config/tool'\n"),
        "{lines}"
    );
    let session = crate::run::session(&nix, flake.path(), None, cache.path()).unwrap();
    let set = session.resolved(|name| (name == "HOME").then(|| "/home/someone".to_owned()));
    assert!(
        set.contains(&("TOOL_CONFIG".to_owned(), "/home/someone/.config/tool".to_owned())),
        "{set:?}"
    );
    // A path that leaves the home folder, or a variable the shell sets, is refused.
    for (variable, under) in [
        ("TOOL_CONFIG", "../elsewhere"),
        ("TOOL_CONFIG", "/etc/tool"),
        ("GREETING", "x"),
    ] {
        *nix.under_home.borrow_mut() = [(variable.to_owned(), under.to_owned())].into();
        let error = shell_env(&nix, flake.path(), None, cache.path()).unwrap_err();
        assert!(error.contains("provable.underHome"), "{error}");
    }
    nix.under_home.borrow_mut().clear();

    // The check's own command, then another one, each in a kept scratch folder.
    let run_cache = tempfile::tempdir().unwrap();
    let mut options = RunOptions {
        flake: flake.path().into(),
        check: "unit".into(),
        command: vec![],
        state: run_cache.path().join("state"),
        // Its own folder: run holds the check's shell, which would keep the shell the session
        // moves away from below.
        cache: CacheConfig {
            root: run_cache.path().into(),
            ..no_cache()
        },
    };
    let prepared = prepare_run(&nix, &options).unwrap();
    assert!(start(&prepared).unwrap().success());
    assert_eq!(fs::read_to_string(prepared.scratch.join("ran")).unwrap(), "ran\n");
    options.command = vec!["cat".into(), "a.txt".into()];
    let prepared = prepare_run(&nix, &options).unwrap();
    assert_eq!(prepared.program, bin.join("cat").to_str().unwrap());
    assert!(start(&prepared).unwrap().success());
    assert!(prepared.directory.join("a.txt").is_file());
    options.check = "nope".into();
    assert!(prepare_run(&nix, &options).unwrap_err().contains("no check named"));

    // The shell's environment is held by a root: a collection takes what nothing holds and
    // leaves the environment.
    let root = crate::roots::shell_root(cache.path(), &flake_path, "devShells.test-system.default");
    let profile = root.join(crate::roots::SHELL_PROFILE);
    let env = store.path().join("env-shell.drv");
    assert_eq!(fs::canonicalize(&profile).unwrap(), env.canonicalize().unwrap());
    fs::write(store.path().join("unheld"), "").unwrap();
    let mut removed = collect(store.path(), cache.path());
    removed.retain(|name| name == "unheld" || name == "env-shell.drv");
    assert_eq!(removed, ["unheld"]);

    // A new shell replaces the root: one generation is left, and the old shell may go.
    let newer = ShellRef {
        path: store.path().join("shell2").to_str().unwrap().into(),
        drv: "shell2.drv".into(),
    };
    let json = nix.dev_envs.borrow()["shell.drv"].clone();
    nix.dev_envs.borrow_mut().insert("shell2.drv".into(), json);
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), newer.clone());
    let lines = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    assert!(
        lines.contains(&format!("export PROVABLE_SHELL='{} ", newer.path)),
        "{lines}"
    );
    let warning = stale_shell(&nix, Some(&format!("{} {from}", shell.path))).unwrap();
    assert!(warning.contains(&newer.path), "{warning}");
    let generations: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with("-link"))
        .collect();
    assert_eq!(generations.len(), 1, "{generations:?}");
    assert!(collect(store.path(), cache.path()).contains(&"env-shell.drv".to_owned()));
    assert!(store.path().join("env-shell2.drv").exists());
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), shell.clone());

    // A cache folder that cannot be written is an error that names it: no shell is printed
    // without its root.
    let error = shell_env(&nix, flake.path(), None, Path::new("/nonexistent/cache")).unwrap_err();
    assert!(
        error.contains("could not be held from garbage collection under /nonexistent/cache"),
        "{error}"
    );
}

/// Real Nix with a shell: a fixture flake on the development shell's own nixpkgs declares a
/// check whose bare program comes from its shell, and one whose shell has a shellHook.
/// `provable shell-env` reads the same shell.
#[test]
fn real_nix_runs_a_check_in_its_shell_and_refuses_a_shell_hook() {
    let flake = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    fs::create_dir(flake.path().join("src")).unwrap();
    fs::write(flake.path().join("src/value.txt"), "42\n").unwrap();
    let system = NixCli.system().unwrap();
    // nixpkgs is locked; a small folder is not, until the test locks it. A folder, so that
    // Nix locks it without the network a check does not have.
    let nixpkgs_input = nixpkgs_input(flake.path());
    let extra = tempfile::tempdir().unwrap();
    fs::write(extra.path().join("note"), "unlocked\n").unwrap();
    let extra = extra.path().display();
    fs::write(
        flake.path().join("flake.nix"),
        format!(
            r#"{{
  inputs.nixpkgs.url = "{nixpkgs_input}";
  inputs.extra = {{ url = "path:{extra}"; flake = false; }};
  outputs = {{ self, nixpkgs, extra }}:
    let
      pkgs = nixpkgs.legacyPackages.{system:?};
      shell = pkgs.mkShellNoCC {{ packages = [ pkgs.gitMinimal ]; ANSWER = "42"; }};
      check = s: {{
        shell = s;
        inputs = ./src;
        command = [ "bash" "-c" "git --version && read v < value.txt && test $v = $ANSWER && echo 43 > value.txt" ];
      }};
    in {{
      devShells.{system:?}.default = shell;
      provable.homes = [ "TOOL_HOME" ];
      provable.checks.{system:?} = {{
        answer = check shell;
        hooked = check (shell.overrideAttrs {{ shellHook = "export ANSWER=42"; }});
      }};
    }};
}}
"#
        ),
    )
    .unwrap();
    let cache = tempfile::tempdir().unwrap();
    let options = Options {
        flake: flake.path().into(),
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };

    // An input the flake does not lock is refused, and provable leaves flake.lock as it was:
    // the project locks it.
    let lock = fs::read_to_string(flake.path().join("flake.lock")).unwrap();
    let unlocked = check(&NixCli, &options).unwrap_err();
    assert!(
        unlocked.contains("does not lock every input") && unlocked.contains("run `nix flake lock`"),
        "{unlocked}"
    );
    assert_eq!(fs::read_to_string(flake.path().join("flake.lock")).unwrap(), lock);
    run_in(flake.path(), "nix", &["flake", "lock"]);

    let first = check(&NixCli, &options).unwrap();
    assert_eq!(
        states(&first),
        [("answer".into(), State::Succeeded), ("hooked".into(), State::Failed)],
        "{first:#?}"
    );
    let answer = &first.outcomes[0].record;
    assert!(answer.processes[0].program.starts_with("/nix/store/"), "{answer:#?}");
    // This machine's store was read for what each phase gained: its database is Nix's own.
    let gained = &answer.output["store"];
    assert!(
        gained.get("unread").is_none()
            && ["realise", "prepare", "command"]
                .iter()
                .all(|phase| gained[phase].is_object()),
        "{gained}"
    );
    assert!(answer.output["shell"].as_str().unwrap().starts_with("/nix/store/"));
    let hooked = first.outcomes[1].record.cause.as_ref().unwrap();
    assert_eq!(hooked.code, "shell_hook_refused", "{hooked:#?}");
    assert_eq!(
        phase_names(answer),
        [
            "key", "realise", "manifest", "explain", "shell", "copy", "watch", "command", "marks"
        ]
    );
    // A refused step is timed as far as it got.
    assert_eq!(
        phase_names(&first.outcomes[1].record),
        ["key", "realise", "manifest", "explain", "shell"]
    );

    // Nix itself names the check's shell environment as held; a pass holds nothing.
    let flake_dir = flake.path().canonicalize().unwrap();
    let root = crate::roots::check_root(cache.path(), &flake_dir, "answer");
    let env = fs::canonicalize(root.join(crate::roots::SHELL_PROFILE)).unwrap();
    assert!(gc_roots(&env).contains(&root.display().to_string()), "{env:?}");
    assert_eq!(answer.output["roots"].get("pass"), None);

    // What failed runs first now; the pass is reused after it.
    let second = check(&NixCli, &options).unwrap();
    assert_eq!(states(&second)[0], ("hooked".into(), State::Failed));
    assert_eq!(states(&second)[1], ("answer".into(), State::Reused));
    assert_eq!(phase_names(&second.outcomes[1].record), ["key"]);

    let lines = shell_env(&NixCli, flake.path(), None, cache.path()).unwrap();
    let root = crate::roots::shell_root(cache.path(), &flake_dir, &format!("devShells.{system}.default"));
    let env = fs::canonicalize(root.join(crate::roots::SHELL_PROFILE)).unwrap();
    assert!(gc_roots(&env).contains(&root.display().to_string()), "{env:?}");
    assert!(lines.contains("export ANSWER='42'\n"), "{lines}");
    assert!(lines.contains(&format!(
        "export PROVABLE_SHELL='{} ",
        answer.output["shell"].as_str().unwrap()
    )));
    assert!(!lines.contains("export HOME="), "{lines}");
    // The flake's declared tool home, as real Nix evaluates it.
    assert!(lines.contains("/homes/TOOL_HOME'\n"), "{lines}");
}

/// A check whose shell cannot be read says, when the store no longer has the shell's
/// derivation, what let it go: a collection of provable's that deleted it, or that nothing
/// of provable's did. A shell whose derivation is there says only that it could not be read.
#[test]
fn a_shell_whose_derivation_is_gone_says_what_let_it_go() {
    let store = tempfile::tempdir().unwrap();
    let state = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let src = store.path().join("src");
    fs::create_dir(&src).unwrap();
    let drv = store.path().join("abc-shell.drv");
    let shell = ShellRef {
        path: store.path().join("abc-shell").display().to_string(),
        drv: drv.display().to_string(),
    };
    let nix = FakeNix::new(
        store.path(),
        vec![Spec {
            shell: Some(shell),
            ..spec("app", &acts(store.path(), "app", &["say hi"]), &src)
        }],
    );
    let options = Options {
        cache: cache_in(cache.path()),
        ..plain_options(state.path())
    };
    let cause = || {
        let report = check(&nix, &options).unwrap();
        let record = &report.outcomes[0].record;
        assert_eq!(record.state, State::Failed, "{record:?}");
        record.cause.clone().unwrap()
    };

    // Gone, and nothing of provable's let it go.
    let first = cause();
    assert_eq!(first.code, "shell_unreadable");
    assert!(
        first.summary.ends_with("so something else deleted it"),
        "{}",
        first.summary
    );
    assert_eq!(first.details["gone"]["path"], drv.display().to_string());

    // A collection of provable's deleted it: the step says when, and which process.
    crate::roots::note(
        &cache.path().join("collections/collected.jsonl"),
        &serde_json::json!({ "at": "2026-12-20T08:23:54.467Z", "path": drv.display().to_string(), "pid": 17499 })
            .to_string(),
        1 << 20,
    )
    .unwrap();
    let second = cause();
    assert!(
        second
            .summary
            .ends_with("and provable's garbage collection at 2026-12-20T08:23:54.467Z (process 17499) deleted it"),
        "{}",
        second.summary
    );
    assert_eq!(second.details["gone"]["collected"].as_array().unwrap().len(), 1);

    // There, and still not readable: nothing is said of what let it go.
    fs::write(&drv, "Derive(...)").unwrap();
    let third = cause();
    assert_eq!(third.summary, "the shell of app could not be read");
    assert!(third.details.get("gone").is_none(), "{:?}", third.details);
}

/// A flake's key is the same while its tracked files are, and another when one changes, is
/// committed or is staged; a file Git does not track, which Nix does not read, changes
/// nothing. A flake in no repository has no key.
#[test]
fn a_tree_key_follows_the_tracked_files() {
    use crate::tree::key;
    let plain = tempfile::tempdir().unwrap();
    assert_eq!(key(plain.path()), None);

    let repo = tempfile::tempdir().unwrap();
    fs::create_dir(repo.path().join("sub dir")).unwrap();
    fs::write(repo.path().join("flake.nix"), "{ }").unwrap();
    fs::write(repo.path().join("sub dir/a file"), "one").unwrap();
    committed(repo.path());
    let first = key(repo.path()).unwrap();
    assert_eq!(key(repo.path()).unwrap(), first);
    // From a folder inside the repository it is the same repository's.
    assert_eq!(key(&repo.path().join("sub dir")).unwrap(), first);
    fs::write(repo.path().join("untracked"), "x").unwrap();
    assert_eq!(key(repo.path()).unwrap(), first);

    fs::write(repo.path().join("sub dir/a file"), "two").unwrap();
    let changed = key(repo.path()).unwrap();
    assert_ne!(changed, first);
    // Changed again, to another size: Git's line for the file is the same, the file is not.
    fs::write(repo.path().join("sub dir/a file"), "three").unwrap();
    let again = key(repo.path()).unwrap();
    assert_ne!(again, changed);
    run_in(repo.path(), "git", &["add", "untracked"]);
    let staged = key(repo.path()).unwrap();
    assert_ne!(staged, again);
    let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
    run_in(
        repo.path(),
        "git",
        &[&identity[..], &["commit", "-q", "-a", "-m", "second"]].concat(),
    );
    let second = key(repo.path()).unwrap();
    assert!(![&first, &changed, &again, &staged].contains(&&second));
}

/// A flake in a Git repository with a fake shell `shell.drv` of these variables, and the
/// fake Nix that has it.
fn project_with_shell(store: &Path, flake: &Path, variables: &[(&str, &str)]) -> (FakeNix, ShellRef) {
    fs::write(flake.join("flake.nix"), "{ }").unwrap();
    committed(flake);
    let shell = ShellRef {
        path: store.join("shell").to_str().unwrap().into(),
        drv: "shell.drv".into(),
    };
    let nix = FakeNix::new(store, vec![]);
    nix.dev_envs
        .borrow_mut()
        .insert("shell.drv".into(), dev_env(variables, ""));
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), shell.clone());
    (nix, shell)
}

/// What `provable shell-env` prints for a POSIX shell.
fn shell_env(nix: &dyn Nix, flake: &Path, attribute: Option<&str>, cache: &Path) -> Result<String, String> {
    session(nix, flake, attribute, cache).map(|session| session.exports())
}

/// An edit that breaks a project's shell fails every load until it is repaired, each time by
/// evaluating again, and never gives the shell from before unasked. Asked for, that shell is
/// the one used last in this checkout for this attribute, and is held from collection.
#[test]
fn a_broken_shell_is_repaired_in_the_one_that_last_loaded() {
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let (nix, shell) = project_with_shell(store.path(), flake.path(), &[("PATH", "/shell/bin"), ("A", "1")]);
    let default = "devShells.test-system.default";
    let now = || shell_env(&nix, flake.path(), None, cache.path());
    let last = || last_session(&nix, flake.path(), None, cache.path()).map(|session| session.exports());
    let edit = |text: &str| fs::write(flake.path().join("flake.nix"), text).unwrap();

    // Broken before any shell loaded: there is none to ask for, and none is offered.
    nix.shells.borrow_mut().remove(default);
    assert_eq!(now().unwrap_err(), format!("no shell {default}"));
    assert!(last().unwrap_err().starts_with("no shell that loaded from "));
    nix.shells.borrow_mut().insert(default.into(), shell.clone());
    let first = now().unwrap();
    assert_eq!(last().unwrap(), first);

    // Broken by an edit: the load fails and says how to ask for the shell from before, which
    // asking for does not make the project's shell.
    edit("{ broken");
    nix.shells.borrow_mut().remove(default);
    for _ in 0..2 {
        let error = now().unwrap_err();
        assert!(
            error.starts_with(&format!("no shell {default}\n")) && error.contains("--last"),
            "{error}"
        );
        assert_eq!(last().unwrap(), first);
    }
    assert!(!collect(store.path(), cache.path()).contains(&"env-shell.drv".to_owned()));
    // Another attribute, and another checkout, have no such shell.
    assert!(last_session(&nix, flake.path(), Some("devShells.test-system.other"), cache.path()).is_err());
    let elsewhere = tempfile::tempdir().unwrap();
    assert!(last_session(&nix, elsewhere.path(), None, cache.path()).is_err());

    // What was wrong was outside the files: with the same files, the next load has the shell.
    let repaired = ShellRef {
        path: store.path().join("repaired").to_str().unwrap().into(),
        drv: "repaired.drv".into(),
    };
    nix.dev_envs.borrow_mut().insert(
        "repaired.drv".into(),
        dev_env(&[("PATH", "/shell/bin"), ("A", "2")], ""),
    );
    nix.shells.borrow_mut().insert(default.into(), repaired);
    let second = now().unwrap();
    assert!(second.contains("export A='2'\n"), "{second}");
    assert_eq!(last().unwrap(), second);

    // The last shell is the one used last, not the one evaluated last.
    edit("{ }");
    assert_eq!(now().unwrap(), first);
    assert_eq!(last().unwrap(), first);
}

/// A session is evaluated once for each state of its project's tracked files: while they are
/// the same it is read from the shell's root and Nix is not asked for the shell, and a
/// changed file evaluates again. Without the root's hold on the shell nothing is remembered.
#[test]
fn a_session_is_remembered_until_a_tracked_file_changes() {
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let (nix, shell) = project_with_shell(store.path(), flake.path(), &[("PATH", "/shell/bin"), ("A", "1")]);
    *nix.homes.borrow_mut() = vec!["TOOL_HOME".into()];
    let first = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    assert!(
        first.contains("export A='1'\n") && first.contains("/homes/TOOL_HOME'\n"),
        "{first}"
    );

    // Nix now has another shell there, and is not asked: the files are the same.
    let other = ShellRef {
        path: store.path().join("other").to_str().unwrap().into(),
        drv: "other.drv".into(),
    };
    nix.dev_envs
        .borrow_mut()
        .insert("other.drv".into(), dev_env(&[("PATH", "/other/bin"), ("A", "2")], ""));
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), other.clone());
    assert_eq!(shell_env(&nix, flake.path(), None, cache.path()).unwrap(), first);

    fs::write(flake.path().join("flake.nix"), "{ a = 1; }").unwrap();
    let second = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
    assert!(second.contains("export A='2'\n"), "{second}");
    assert!(
        second.contains(&format!("export PROVABLE_SHELL='{} ", other.path)),
        "{second}"
    );

    // The root no longer holds the shell: what it remembers is not used.
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), shell.clone());
    let flake_path = flake.path().canonicalize().unwrap();
    let root = crate::roots::shell_root(cache.path(), &flake_path, "devShells.test-system.default");
    // The generation of the profile is the root Nix knows; the session names it.
    let generation = fs::read_link(root.join(crate::roots::SHELL_PROFILE)).unwrap();
    fs::remove_file(root.join(generation)).unwrap();
    assert!(
        shell_env(&nix, flake.path(), None, cache.path())
            .unwrap()
            .contains("export A='1'\n")
    );
}

/// A project gone back to a state it was in, as to another branch and back, has that state's
/// shell without Nix being asked for it, and each remembered state's shell is held from
/// collection. A root remembers the few states used last: the one used longest ago is
/// forgotten, its shell let go, and evaluated again when the project is next in it.
#[test]
fn a_project_back_in_a_state_it_was_in_has_that_states_shell_unevaluated() {
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let (nix, _) = project_with_shell(store.path(), flake.path(), &[("PATH", "/shell/bin"), ("A", "0")]);
    let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
    // The shell Nix has now: one of its own for each state, so which was evaluated shows.
    let has = |answer: usize| {
        let drv = format!("shell{answer}.drv");
        let answer = answer.to_string();
        nix.dev_envs
            .borrow_mut()
            .insert(drv.clone(), dev_env(&[("PATH", "/shell/bin"), ("A", &answer)], ""));
        nix.shells.borrow_mut().insert(
            "devShells.test-system.default".into(),
            ShellRef {
                path: store.path().join(format!("shell{answer}")).to_str().unwrap().into(),
                drv,
            },
        );
    };
    let commit = |state: usize| {
        fs::write(flake.path().join("flake.nix"), format!("{{ state = {state}; }}")).unwrap();
        let message = format!("state {state}");
        run_in(
            flake.path(),
            "git",
            &[&identity[..], &["commit", "-q", "-a", "-m", &message]].concat(),
        );
        run_in(flake.path(), "git", &["tag", &message.replace(' ', "-")]);
    };
    let at = |state: usize| {
        run_in(
            flake.path(),
            "git",
            &["checkout", "-q", "--detach", &format!("state-{state}")],
        );
    };
    let answer = || {
        let lines = shell_env(&nix, flake.path(), None, cache.path()).unwrap();
        let line = lines.lines().find(|line| line.starts_with("export A=")).unwrap();
        line.trim_start_matches("export A=").trim_matches('\'').to_owned()
    };
    let held = |state: usize| !collect(store.path(), cache.path()).contains(&format!("env-shell{state}.drv"));

    // Two states, each evaluated once.
    for state in [1, 2] {
        commit(state);
        has(state);
        assert_eq!(answer(), state.to_string());
    }
    // Back and forth: Nix has another shell there now, and is not asked.
    has(9);
    for state in [1, 2, 1] {
        at(state);
        assert_eq!(answer(), state.to_string());
    }
    assert!(held(1) && held(2));

    // Three more states: with the two there are five, one more than a root remembers. State
    // 2 was used longest ago, so its shell is let go; state 1's, used since, is kept.
    at(2);
    for state in [3, 4, 5] {
        commit(state);
        has(state);
        assert_eq!(answer(), state.to_string());
    }
    assert_eq!(crate::run::SESSIONS_KEPT, 4);
    let flake_path = flake.path().canonicalize().unwrap();
    let root = crate::roots::shell_root(cache.path(), &flake_path, "devShells.test-system.default");
    let generations = || {
        fs::read_dir(&root)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.ends_with("-link"))
            .count()
    };
    assert_eq!(generations(), 4);
    assert!(store.path().join("env-shell2.drv").exists());
    assert!(!held(2), "the forgotten state's shell may be collected");
    has(9);
    at(1);
    assert_eq!(answer(), "1");
    at(2);
    assert_eq!(answer(), "9", "a forgotten state is evaluated again");
    assert_eq!(generations(), 4);
}

/// Before each prompt a session gets the shell of the project it is in: loaded on entering,
/// nothing while it is current, loaded again over what was there before when the project's
/// shell changes, and taken away on leaving. A project in no named folder, and a shell
/// loaded another way, are left alone. A shell that cannot be loaded is said once.
#[test]
fn a_prompt_loads_reloads_and_unloads_a_projects_shell() {
    use crate::hook::{BEFORE_VARIABLE, Format, Prompt, prompt};
    use std::collections::BTreeMap;
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let (nix, shell) = project_with_shell(store.path(), flake.path(), &[("PATH", "/shell/bin"), ("A", "it's")]);
    let flake_path = flake.path().canonicalize().unwrap();
    fs::create_dir(flake_path.join("deep")).unwrap();
    let within = [flake_path.clone()];
    // A session's variables, changed by evaluating what a prompt prints (POSIX lines).
    let session: RefCell<BTreeMap<String, String>> = RefCell::new(BTreeMap::from([
        ("PATH".into(), "/usr/bin".into()),
        ("A".into(), "mine".into()),
        ("TMPDIR".into(), "/tmp/t".into()),
    ]));
    let at = |directory: &Path, within: &[PathBuf], format: Format| {
        prompt(&nix, directory, within, None, cache.path(), format, &|name| {
            session.borrow().get(name).cloned()
        })
    };
    let evaluate = |lines: &str| {
        for line in lines.lines() {
            let mut session = session.borrow_mut();
            if let Some(name) = line.strip_prefix("unset ") {
                session.remove(name);
            } else {
                let (name, value) = line.strip_prefix("export ").unwrap().split_once('=').unwrap();
                let value = value.strip_prefix('\'').unwrap().strip_suffix('\'').unwrap();
                session.insert(name.into(), value.replace(r"'\''", "'"));
            }
        }
    };
    let loaded = format!("{} {}#devShells.test-system.default", shell.path, flake_path.display());

    // Not in a named folder: nothing, whatever is there.
    assert_eq!(
        at(&flake_path, &[outside.path().into()], Format::Posix),
        Prompt::default()
    );
    assert_eq!(at(outside.path(), &within, Format::Posix), Prompt::default());

    // Entering, from a folder inside the project.
    let entered = at(&flake_path.join("deep"), &within, Format::Posix);
    assert!(
        entered.said.as_ref().unwrap().contains("loaded the shell of"),
        "{entered:?}"
    );
    evaluate(&entered.evaluate);
    assert_eq!(session.borrow()["PATH"], "/shell/bin:/usr/bin");
    assert_eq!(session.borrow()["A"], "it's");
    assert_eq!(session.borrow()["NIX_BUILD_TOP"], "/tmp/t");
    assert_eq!(session.borrow()["PROVABLE_SHELL"], loaded);
    let before: BTreeMap<String, Option<String>> = serde_json::from_str(&session.borrow()[BEFORE_VARIABLE]).unwrap();
    assert_eq!(before["A"], Some("mine".into()));
    assert_eq!(before["PROVABLE_SHELL"], None);
    // Current: nothing, and the same for fish.
    assert_eq!(at(&flake_path, &within, Format::Posix), Prompt::default());
    assert_eq!(at(&flake_path, &within, Format::Fish), Prompt::default());

    // The project's shell changes: the new one is loaded over what was there before the old,
    // so PATH holds one shell, and a variable only the old shell set is gone.
    let other = ShellRef {
        path: store.path().join("other").to_str().unwrap().into(),
        drv: "other.drv".into(),
    };
    nix.dev_envs
        .borrow_mut()
        .insert("other.drv".into(), dev_env(&[("PATH", "/other/bin"), ("B", "2")], ""));
    nix.shells
        .borrow_mut()
        .insert("devShells.test-system.default".into(), other.clone());
    assert_eq!(
        at(&flake_path, &within, Format::Posix),
        Prompt::default(),
        "the files are the same"
    );
    fs::write(flake_path.join("flake.nix"), "{ a = 1; }").unwrap();
    let changed = at(&flake_path, &within, Format::Posix);
    assert!(
        changed.said.as_ref().unwrap().contains("changed, loaded again"),
        "{changed:?}"
    );
    evaluate(&changed.evaluate);
    assert_eq!(session.borrow()["PATH"], "/other/bin:/usr/bin");
    assert_eq!(session.borrow()["A"], "mine");
    assert_eq!(session.borrow()["B"], "2");
    assert!(session.borrow()["PROVABLE_SHELL"].starts_with(&other.path));

    // In fish's words the same change would read so.
    let fish = {
        let was = session.borrow().clone();
        *session.borrow_mut() = BTreeMap::from([("PATH".into(), "/usr/bin".into())]);
        let fish = at(&flake_path, &within, Format::Fish).evaluate;
        *session.borrow_mut() = was;
        fish
    };
    assert!(fish.contains("set -gx --path PATH '/other/bin:/usr/bin'\n"), "{fish}");
    assert!(fish.contains("set -gx B '2'\n"), "{fish}");

    // A shell that cannot be loaded leaves the session as it is, and is said once for each
    // state of the files.
    nix.shells.borrow_mut().clear();
    fs::write(flake_path.join("flake.nix"), "{ a = 2; }").unwrap();
    let failed = at(&flake_path, &within, Format::Posix);
    assert_eq!(failed.evaluate, "");
    assert!(
        failed.said.as_ref().unwrap().contains("could not be loaded: no shell"),
        "{failed:?}"
    );
    assert_eq!(at(&flake_path, &within, Format::Posix), Prompt::default());
    fs::write(flake_path.join("flake.nix"), "{ a = 33; }").unwrap();
    assert!(at(&flake_path, &within, Format::Posix).said.is_some());
    assert!(session.borrow()["PROVABLE_SHELL"].starts_with(&other.path));

    // Leaving: everything is as it was before any shell.
    let left = at(outside.path(), &within, Format::Posix);
    assert!(left.said.as_ref().unwrap().contains("unloaded"), "{left:?}");
    evaluate(&left.evaluate);
    assert_eq!(
        *session.borrow(),
        BTreeMap::from([
            ("PATH".into(), "/usr/bin".into()),
            ("A".into(), "mine".into()),
            ("TMPDIR".into(), "/tmp/t".into()),
        ])
    );

    // A shell loaded another way has no record of what was before it: it is left alone,
    // inside the project and outside.
    session
        .borrow_mut()
        .insert("PROVABLE_SHELL".into(), "/nix/store/x /elsewhere#shell".into());
    assert_eq!(at(&flake_path, &within, Format::Posix), Prompt::default());
    assert_eq!(at(outside.path(), &within, Format::Posix), Prompt::default());
}

/// The lines `provable shell-hook` and `provable shell-env --deferred` print name the command
/// and every folder as one quoted word each.
#[test]
fn a_hook_and_a_deferred_line_name_the_command_and_folders() {
    use crate::hook::{Shell, deferred, script};
    let provable = Path::new("/opt/pro vable");
    let within = [PathBuf::from("/work/it's")];
    let fish = script(Shell::Fish, provable, &within, "devShells.s.default", Path::new("/c"));
    assert_eq!(
        fish,
        "function __provable_shell --on-event fish_prompt\n    '/opt/pro vable' shell-env --format fish \
         --cache '/c' --within '/work/it\\'s' 'devShells.s.default' | source\nend\n"
    );
    let call = "'/opt/pro vable' shell-env --format posix --cache '/c' --within '/work/it'\\''s' 'devShells.s.default'";
    let zsh = script(Shell::Zsh, provable, &within, "devShells.s.default", Path::new("/c"));
    assert!(zsh.contains(&format!("eval \"$({call})\"")) && zsh.contains("add-zsh-hook precmd __provable_shell\n"));
    let bash = script(Shell::Bash, provable, &within, "devShells.s.default", Path::new("/c"));
    assert!(bash.contains(&format!("eval \"$({call})\"")) && bash.contains("PROMPT_COMMAND=\"__provable_shell"));

    // The deferred line.
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), vec![]);
    let package = store.path().join("abc-provable");
    fs::create_dir_all(package.join("bin")).unwrap();
    let line = deferred(&nix, &package.join("bin/provable"), flake.path(), None, cache.path()).unwrap();
    let flake_path = flake.path().canonicalize().unwrap();
    assert_eq!(
        line,
        format!(
            "eval \"$('{}' shell-env --flake '{}' --cache '{}' 'devShells.test-system.default')\"\n",
            package.join("bin/provable").display(),
            flake_path.display(),
            cache.path().display()
        )
    );
}

/// The `provable` a session's lines name is held for as long as the session calls it: not
/// let go because a newer session of the same project names another, and let go once no
/// session has called it for its time to live.
#[test]
fn a_provable_a_session_names_is_held_while_the_session_calls_it() {
    use crate::hook::{COMMAND_LINK, command_used, deferred};
    use std::time::{Duration, SystemTime};
    let store = tempfile::tempdir().unwrap();
    let flake = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let nix = FakeNix::new(store.path(), vec![]);
    let session = |name: &str| {
        let package = store.path().join(name);
        fs::create_dir_all(package.join("bin")).unwrap();
        let provable = package.join("bin/provable");
        deferred(&nix, &provable, flake.path(), None, cache.path()).unwrap();
        (provable, package)
    };
    // What the links in the roots folder hold.
    let held = || {
        let mut held = vec![];
        for root in fs::read_dir(cache.path().join("roots")).unwrap() {
            if let Ok(to) = fs::read_link(root.unwrap().path().join(COMMAND_LINK)) {
                held.push(to);
            }
        }
        held.sort();
        held
    };
    let (older, older_package) = session("a-provable");
    let (newer, newer_package) = session("b-provable");
    assert_eq!(held(), [older_package.clone(), newer_package.clone()]);

    // Eight days on, only the older session has run a command.
    let root = |package: &Path| crate::roots::command_root(cache.path(), &package.display().to_string());
    let days = Duration::from_secs(8 * 24 * 60 * 60);
    aged(&root(&older_package), days);
    aged(&root(&newer_package), days);
    command_used(&nix, &older, cache.path()).unwrap();
    crate::roots::expire(&nix, cache.path(), SystemTime::now()).unwrap();
    assert_eq!(held(), std::slice::from_ref(&older_package));

    // Calling one that no session's lines name holds nothing.
    command_used(&nix, &newer, cache.path()).unwrap();
    assert_eq!(held(), [older_package]);
}
