//! The `provable` command in real shells, with real Nix: bash, fish and zsh each evaluate
//! what `provable shell-hook` prints and then get a project's shell on entering it, the new
//! one when it changes and their own environment back on leaving; and a POSIX shell that
//! evaluates the line `provable shell-env --deferred` prints gets the shell the project has
//! at that moment.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The built command: where nextest put it when the tests run from an archive, else where
/// Cargo built it.
fn provable() -> PathBuf {
    std::env::var_os("NEXTEST_BIN_EXE_provable")
        .map(PathBuf::from)
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_provable").into())
}

fn run_in(dir: &Path, program: &str, args: &[&str]) -> String {
    let output = Command::new(program).args(args).current_dir(dir).output().unwrap();
    assert!(output.status.success(), "{program} {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// A flake whose default shell sets `ANSWER`.
fn flake(nixpkgs: &str, system: &str, answer: u32) -> String {
    format!(
        r#"{{
  inputs.nixpkgs.url = "path:{nixpkgs}";
  outputs = {{ self, nixpkgs }}: {{
    devShells.{system:?}.default = nixpkgs.legacyPackages.{system:?}.mkShellNoCC {{ ANSWER = "{answer}"; }};
  }};
}}
"#
    )
}

/// `script` run by `shell` in a session that has no shell loaded and the test's cache.
fn run(shell: &str, arguments: &[&str], script: &str, cache: &Path) -> (String, String) {
    let output = Command::new(shell)
        .args(arguments)
        .arg(script)
        .env_remove("PROVABLE_SHELL")
        .env_remove("PROVABLE_SHELL_BEFORE")
        .env_remove("ANSWER")
        .env("XDG_CACHE_HOME", cache)
        .output()
        .unwrap();
    let (out, said) = (
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    );
    assert!(output.status.success(), "{shell}: {out}\n{said}");
    (out, said)
}

#[test]
fn real_shells_follow_a_projects_shell() {
    let nixpkgs = std::env::var("PROVABLE_TEST_NIXPKGS")
        .expect("PROVABLE_TEST_NIXPKGS names a nixpkgs source; the development shell sets it");
    let provable = provable();
    let provable = provable.to_str().unwrap();
    let system = run_in(
        Path::new("/"),
        "nix",
        &["eval", "--raw", "--impure", "--expr", "builtins.currentSystem"],
    );
    let work = tempfile::tempdir().unwrap();
    let work = work.path().canonicalize().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let project = work.join("project");
    fs::create_dir_all(project.join("deep")).unwrap();
    fs::write(project.join("flake.nix"), flake(&nixpkgs, &system, 42)).unwrap();
    fs::write(work.join("next.nix"), flake(&nixpkgs, &system, 43)).unwrap();
    run_in(&project, "git", &["init", "-q", "-b", "main"]);
    run_in(&project, "git", &["add", "flake.nix"]);
    run_in(&project, "nix", &["flake", "lock"]);
    run_in(&project, "git", &["add", "flake.lock"]);
    let identity = ["-c", "user.name=test", "-c", "user.email=test@example.invalid"];
    run_in(
        &project,
        "git",
        &[&identity[..], &["commit", "-q", "-m", "first"]].concat(),
    );
    let (work, deep) = (work.to_str().unwrap(), project.join("deep"));
    let deep = deep.to_str().unwrap();

    // What each shell is asked: a prompt outside, one inside, a second inside, one after the
    // project's shell changed, and one outside again. A prompt is the hook the lines installed.
    // The changed flake is copied with its time of change, so it is one state of the files
    // each time: Nix evaluates the two states for the first shell, and the others are given
    // what the root remembers.
    let steps = |prompt: &str, path: &str| {
        format!(
            "cd /; {prompt}; echo \"outside:${{ANSWER:-none}}\"\n\
             cd '{deep}'; {prompt}; echo \"inside:$ANSWER:$PROVABLE_SHELL\"; echo \"path:{path}\"\n\
             {prompt}; echo \"again:$ANSWER:{path}\"\n\
             cp -p '{work}/next.nix' ../flake.nix; {prompt}; echo \"changed:$ANSWER:{path}\"\n\
             cd /; {prompt}; echo \"left:${{ANSWER:-none}}:${{PROVABLE_SHELL:-none}}:{path}\"\n"
        )
    };
    let hooked = |shell: &str| format!("{provable} shell-hook {shell} '{work}'");
    let shells: [(&str, Vec<&str>, String); 3] = [
        (
            "bash",
            vec!["--norc", "--noprofile", "-c"],
            format!(
                "before=$PATH; eval \"$({})\"\n{}",
                hooked("bash"),
                steps("eval \"$PROMPT_COMMAND\"", "${PATH%\"$before\"}")
            ),
        ),
        (
            "zsh",
            vec!["-f", "-c"],
            format!(
                "before=$PATH; eval \"$({})\"\n{}",
                hooked("zsh"),
                steps("for hook in $precmd_functions; do $hook; done", "${PATH%\"$before\"}")
            ),
        ),
        (
            "fish",
            vec!["--no-config", "-c"],
            format!(
                "set before (string join : $PATH); {} | source\n\
                 function answer; set -q ANSWER; and echo $ANSWER; or echo none; end\n\
                 function added; string replace -- $before '' (string join : $PATH); end\n\
                 cd /; emit fish_prompt; echo outside:(answer)\n\
                 cd '{deep}'; emit fish_prompt; echo inside:$ANSWER:$PROVABLE_SHELL; echo path:(added)\n\
                 emit fish_prompt; echo again:$ANSWER:(added)\n\
                 cp -p '{work}/next.nix' ../flake.nix; emit fish_prompt; echo changed:$ANSWER:(added)\n\
                 cd /; emit fish_prompt\n\
                 echo left:(answer):(set -q PROVABLE_SHELL; and echo $PROVABLE_SHELL; or echo none):(added)\n",
                hooked("fish"),
            ),
        ),
    ];
    for (shell, arguments, script) in &shells {
        run_in(&project, "git", &["checkout", "-q", "flake.nix"]);
        let (out, said) = run(shell, arguments, script, cache.path());
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines.len(), 6, "{shell}: {script}\n{out}\n{said}");
        assert_eq!(lines[0], "outside:none", "{shell}: {out}\n{said}");
        let inside = lines[1]
            .strip_prefix("inside:42:/nix/store/")
            .unwrap_or_else(|| panic!("{shell}: {out}\n{said}"));
        assert!(
            inside.ends_with(&format!(" {}#devShells.{system}.default", project.display())),
            "{shell}: {out}"
        );
        // What the shell put on PATH, before the session's own: once, however many prompts.
        let added = lines[2].strip_prefix("path:").unwrap();
        assert!(
            added.starts_with("/nix/store/") && added.ends_with(':'),
            "{shell}: {out}"
        );
        assert_eq!(lines[3], format!("again:42:{added}"), "{shell}: {out}");
        // The changed shell has the same packages, so the same PATH, and another ANSWER.
        assert_eq!(lines[4], format!("changed:43:{added}"), "{shell}: {out}\n{said}");
        assert_eq!(lines[5], "left:none:none:", "{shell}: {out}\n{said}");
        let said: Vec<&str> = said.lines().filter(|line| line.starts_with("provable: ")).collect();
        assert_eq!(said.len(), 3, "{shell}: {said:?}");
        assert!(said[0].contains("loaded the shell of") && said[1].contains("changed, loaded again"));
        assert!(said[2].contains("unloaded"), "{shell}: {said:?}");
    }

    // The deferred line: each time it is evaluated it loads the shell the project has then.
    run_in(&project, "git", &["checkout", "-q", "flake.nix"]);
    let cache_dir = cache.path().join("provable");
    let line = run_in(
        &project,
        provable,
        &["shell-env", "--deferred", "--cache", cache_dir.to_str().unwrap()],
    );
    assert!(line.starts_with("eval \"$('") && line.lines().count() == 1, "{line}");
    let script = format!(
        "cd /\n{line}echo \"first:$ANSWER\"\ncp -p '{work}/next.nix' '{}/flake.nix'\n{line}echo \"second:$ANSWER\"\n",
        project.display()
    );
    let (out, said) = run("bash", &["--norc", "--noprofile", "-c"], &script, cache.path());
    assert_eq!(out, "first:42\nsecond:43\n", "{said}");

    // A flake that no longer parses: its shell is refused with Nix's reason, and the command
    // is not started. The shell that last loaded is given when asked for, and says so; the
    // repaired flake then has its own again.
    let asked = |options: &[&str]| {
        let output = Command::new(provable)
            .args(["shell", "--cache", cache_dir.to_str().unwrap()])
            .args(options)
            .args(["--", "sh", "-c", "echo \"answer:$ANSWER\""])
            .current_dir(&project)
            .env_remove("ANSWER")
            .output()
            .unwrap();
        (
            output.status.code(),
            String::from_utf8(output.stdout).unwrap(),
            String::from_utf8(output.stderr).unwrap(),
        )
    };
    fs::write(project.join("flake.nix"), "{ broken").unwrap();
    let (code, out, said) = asked(&[]);
    assert_eq!((code, out.as_str()), (Some(2), ""), "{said}");
    assert!(said.contains("syntax error") && said.contains("--last"), "{said}");
    let (code, out, said) = asked(&["--last"]);
    assert_eq!((code, out.as_str()), (Some(0), "answer:43\n"), "{said}");
    assert!(said.contains("the shell that last loaded"), "{said}");
    run_in(&project, "git", &["checkout", "-q", "flake.nix"]);
    assert_eq!(asked(&[]), (Some(0), "answer:42\n".into(), String::new()));
}
