//! The documents and the help, held to the code.

use super::*;

/// What reads a command: `asked.rs`, and a file for each group of commands.
const ASKED: &str = concat!(
    include_str!("../asked.rs"),
    include_str!("../asked/authority.rs"),
    include_str!("../asked/deploy.rs"),
    include_str!("../asked/machine.rs"),
    include_str!("../asked/root.rs"),
    include_str!("../asked/shell.rs"),
    include_str!("../asked/show.rs"),
);

/// The files of these tests that name a variable only a test has.
const TESTS: &str = concat!(
    include_str!("../tests.rs"),
    include_str!("claims.rs"),
    include_str!("deploy.rs"),
    include_str!("library.rs"),
    include_str!("modules.rs"),
    include_str!("recheck.rs"),
    include_str!("service.rs"),
    include_str!("take.rs"),
);

/// Each `prefix`-started word in `text`: the prefix and the characters `allowed` accepts after it.
fn words(text: &str, prefix: &str, allowed: fn(char) -> bool) -> std::collections::BTreeSet<String> {
    let mut found = std::collections::BTreeSet::new();
    let mut rest = text;
    while let Some(at) = rest.find(prefix) {
        let tail = &rest[at + prefix.len()..];
        let end = tail.find(|c| !allowed(c)).unwrap_or(tail.len());
        if tail[..end].starts_with(|c: char| c.is_ascii_alphabetic()) {
            found.insert(format!("{prefix}{}", &tail[..end]));
        }
        rest = &tail[end..];
    }
    found
}

/// The names of the options a Nix file declares, those meant for no one but the module
/// itself aside: each is described there.
fn module_options(file: &str, nix: &str) -> std::collections::BTreeSet<String> {
    let mut found = std::collections::BTreeSet::new();
    let declared: Vec<(usize, &str)> = nix
        .match_indices(" = lib.mk")
        .filter(|(at, _)| {
            ["Option {", "EnableOption "]
                .iter()
                .any(|kind| nix[at + 9..].starts_with(kind))
        })
        .collect();
    for (nth, (at, _)) in declared.iter().enumerate() {
        let name = nix[..*at].rsplit(char::is_whitespace).next().unwrap();
        let end = declared.get(nth + 1).map_or(nix.len(), |(next, _)| *next);
        let body = &nix[*at..end];
        // The deployments themselves, which the modules name.
        if name == "option" || body.contains("internal = true;") {
            continue;
        }
        assert!(
            body.contains("description = \"") || body.contains("mkEnableOption \""),
            "{file}: {name} has no description"
        );
        found.insert(name.rsplit('.').next().unwrap().to_owned());
    }
    found
}

/// Under Modules, docs/reference.md names the options each Nix file declares, and no others.
#[test]
fn the_reference_names_every_option_of_the_modules() {
    let reference = include_str!("../../../../docs/reference.md");
    let modules = &reference[reference.find("### Modules").unwrap()..];
    for (file, nix) in [
        ("nix/home_manager.nix", include_str!("../../../../nix/home_manager.nix")),
        ("nix/nixos.nix", include_str!("../../../../nix/nixos.nix")),
        ("nix/gate_options.nix", include_str!("../../../../nix/gate_options.nix")),
        (
            "nix/prove_options.nix",
            include_str!("../../../../nix/prove_options.nix"),
        ),
        (
            "nix/deploy_channel_options.nix",
            include_str!("../../../../nix/deploy_channel_options.nix"),
        ),
        (
            "nix/deployment_options.nix",
            include_str!("../../../../nix/deployment_options.nix"),
        ),
        (
            "nix/deploy_options.nix",
            include_str!("../../../../nix/deploy_options.nix"),
        ),
        ("nix/gc_options.nix", include_str!("../../../../nix/gc_options.nix")),
        ("nix/root.nix", include_str!("../../../../nix/root.nix")),
        ("nix/collector.nix", include_str!("../../../../nix/collector.nix")),
    ] {
        let row = modules
            .lines()
            .find(|line| line.contains(&format!("| [{file}]")))
            .unwrap_or_else(|| panic!("no row for {file}"));
        let named: std::collections::BTreeSet<String> = row
            .split(" | ")
            .nth(1)
            .unwrap()
            .split('`')
            .skip(1)
            .step_by(2)
            .map(|name| name.rsplit('.').next().unwrap().to_owned())
            .collect();
        assert_eq!(module_options(file, nix), named, "{file} against docs/reference.md");
    }
}

/// Under Files, docs/reference.md has a row for every schema the code keeps a file of,
/// naming the source file that defines it, and no others.
#[test]
fn the_reference_names_every_record_and_where_it_is_defined() {
    use std::collections::BTreeSet;
    let reference = include_str!("../../../../docs/reference.md");
    let files = &reference[reference.find("## Files").unwrap()..reference.find("### The routes file").unwrap()];
    // This crate's modules, all of them, and the other crates' files that define a record
    // or describe a file, each as the test was compiled with it.
    macro_rules! sources {
        ($folder:literal: $($module:ident)*) => {
            vec![$((
                concat!("crates/provable_cli/src/", $folder, stringify!($module), ".rs"),
                include_str!(concat!("../", $folder, stringify!($module), ".rs")),
            )),*]
        };
    }
    let mut sources = sources!("":
        admit answer ask asked attempt authorities binary_cache brought build change channel check claims collect
        converge crates deploy due elsewhere evidence gate given help hint hold holds hook inline_tests inputs judging
        landed locks machine nix objects observing offered old_runs outputs outstanding passes phases prepared print publish reach recheck red report resources root roots run
        run_view schedule shared shell stands status step steps subject take told tree turn
    );
    let modules: BTreeSet<String> = include_str!("../lib.rs")
        .lines()
        .filter_map(|line| line.strip_prefix("pub mod ")?.strip_suffix(';'))
        .map(|module| format!("crates/provable_cli/src/{module}.rs"))
        .collect();
    assert_eq!(
        sources
            .iter()
            .map(|(path, _)| path.to_string())
            .collect::<BTreeSet<_>>(),
        modules,
        "the modules this test reads against lib.rs"
    );
    // None of them starts Git: `provable_supervise::git` does, so what it says of every call is so.
    let command = sources!("command/": admit authority collect deploy machine mark prove root shell show);
    let git: Vec<&str> = [("crates/provable_cli/src/main.rs", include_str!("../main.rs"))]
        .iter()
        .chain(&command)
        .chain(&sources)
        .filter(|(_, text)| text.contains(r#"Command::new("git")"#))
        .map(|(path, _)| *path)
        .collect();
    assert!(git.is_empty(), "{git:?} start Git");
    sources.extend([
        (
            "crates/provable_cli/src/deploy/attempt.rs",
            include_str!("../deploy/attempt.rs"),
        ),
        (
            "crates/provable_cli/src/deploy/verify.rs",
            include_str!("../deploy/verify.rs"),
        ),
        (
            "crates/provable_computation/src/cache.rs",
            include_str!("../../../provable_computation/src/cache.rs"),
        ),
        (
            "crates/provable_computation/src/confine.rs",
            include_str!("../../../provable_computation/src/confine.rs"),
        ),
        (
            "crates/provable_computation/src/detached.rs",
            include_str!("../../../provable_computation/src/detached.rs"),
        ),
        (
            "crates/provable_computation/src/events.rs",
            include_str!("../../../provable_computation/src/events.rs"),
        ),
        (
            "crates/provable_computation/src/scratch.rs",
            include_str!("../../../provable_computation/src/scratch.rs"),
        ),
        (
            "crates/provable_computation/src/stderr.rs",
            include_str!("../../../provable_computation/src/stderr.rs"),
        ),
        (
            "crates/provable_computation/src/usage.rs",
            include_str!("../../../provable_computation/src/usage.rs"),
        ),
        (
            "crates/provable_judgement/src/lib.rs",
            include_str!("../../../provable_judgement/src/lib.rs"),
        ),
        (
            "crates/provable_judgement/src/admission.rs",
            include_str!("../../../provable_judgement/src/admission.rs"),
        ),
        (
            "crates/provable_judgement/src/manifest.rs",
            include_str!("../../../provable_judgement/src/manifest.rs"),
        ),
        (
            "crates/provable_judgement/src/recheck.rs",
            include_str!("../../../provable_judgement/src/recheck.rs"),
        ),
        (
            "crates/provable_observation/src/channel.rs",
            include_str!("../../../provable_observation/src/channel.rs"),
        ),
        (
            "crates/provable_observation/src/costs.rs",
            include_str!("../../../provable_observation/src/costs.rs"),
        ),
        (
            "crates/provable_observation/src/keys.rs",
            include_str!("../../../provable_observation/src/keys.rs"),
        ),
        (
            "crates/provable_observation/src/marks.rs",
            include_str!("../../../provable_observation/src/marks.rs"),
        ),
        (
            "crates/provable_observation/src/observer.rs",
            include_str!("../../../provable_observation/src/observer.rs"),
        ),
        (
            "crates/provable_observation/src/request.rs",
            include_str!("../../../provable_observation/src/request.rs"),
        ),
        (
            "crates/provable_observation/src/signed.rs",
            include_str!("../../../provable_observation/src/signed.rs"),
        ),
        (
            "crates/provable_observation/src/taken.rs",
            include_str!("../../../provable_observation/src/taken.rs"),
        ),
        (
            "crates/provable_observation/src/verified.rs",
            include_str!("../../../provable_observation/src/verified.rs"),
        ),
        (
            "crates/provable_observation/src/reads.rs",
            include_str!("../../../provable_observation/src/reads.rs"),
        ),
        (
            "crates/provable_observation/src/sample.rs",
            include_str!("../../../provable_observation/src/sample.rs"),
        ),
        (
            "crates/provable_observation/src/signal.rs",
            include_str!("../../../provable_observation/src/signal.rs"),
        ),
        (
            "crates/provable_steps/src/admission.rs",
            include_str!("../../../provable_steps/src/admission.rs"),
        ),
        (
            "crates/provable_steps/src/attempt.rs",
            include_str!("../../../provable_steps/src/attempt.rs"),
        ),
        (
            "crates/provable_steps/src/lib.rs",
            include_str!("../../../provable_steps/src/lib.rs"),
        ),
        (
            "crates/provable_steps/src/take.rs",
            include_str!("../../../provable_steps/src/take.rs"),
        ),
        (
            "crates/provable_steps/src/measurement.rs",
            include_str!("../../../provable_steps/src/measurement.rs"),
        ),
        (
            "crates/provable_steps/src/runs.rs",
            include_str!("../../../provable_steps/src/runs.rs"),
        ),
        (
            "crates/provable_steps/src/service.rs",
            include_str!("../../../provable_steps/src/service.rs"),
        ),
        (
            "crates/provable_effect/src/service.rs",
            include_str!("../../../provable_effect/src/service.rs"),
        ),
    ]);
    // Documents a command prints, which no file holds: its `--json` describes them.
    let printed = [
        "provable.attempt_shown",
        "provable.run_shown",
        "provable.change",
        "provable.converge",
        "provable.check_costs",
        "provable.costs",
        "provable.keys",
    ];
    let mut defined = BTreeSet::new();
    for (path, code) in &sources {
        for line in code.lines() {
            let Some((_, schema)) = line
                .split_once("SCHEMA: &")
                .and_then(|(_, of)| of.split_once("= \"provable."))
            else {
                continue;
            };
            let (schema, _) = schema.rsplit_once(".v").expect("a schema has a version");
            let schema = format!("provable.{schema}");
            if printed.contains(&schema.as_str()) {
                assert!(
                    reference.lines().any(
                        |row| row.starts_with(&format!("| `{schema}` |")) && row.contains(&format!("](../{path})"))
                    ),
                    "no row under Documents printed as JSON for {schema}, with {path}"
                );
                continue;
            }
            assert!(
                files
                    .lines()
                    .any(|row| row.contains(&format!("`{schema}`")) && row.contains(&format!("](../{path})"))),
                "no row under Files for {schema}, with {path}"
            );
            defined.insert(schema);
        }
    }
    let named: BTreeSet<String> = files
        .lines()
        .filter(|line| line.starts_with('|'))
        .flat_map(|row| row.split('`').skip(1).step_by(2))
        .filter(|word| word.starts_with("provable.") && !word.contains('/'))
        .map(str::to_owned)
        .collect();
    assert_eq!(defined, named, "schemas in the code against docs/reference.md, Files");
    for link in files
        .split("](../")
        .skip(1)
        .filter_map(|rest| rest.split_once(')'))
        .map(|(link, _)| link)
    {
        assert!(
            sources.iter().any(|(path, _)| *path == link),
            "{link} is named under Files and is not there"
        );
    }
}

/// What a step's record holds under `output` is described where the record is defined: each
/// name the code writes, and no other.
#[test]
fn a_steps_record_describes_every_output_it_holds() {
    use std::collections::BTreeSet;
    let steps = include_str!("../../../provable_steps/src/lib.rs");
    let described = &steps[steps.find("/// What was observed of the step, by name.").unwrap()..];
    let described = &described[..described.find("pub output:").unwrap()];
    let code: String = [
        include_str!("../phases.rs"),
        include_str!("../admit.rs"),
        include_str!("../steps.rs"),
        include_str!("../build.rs"),
        include_str!("../step.rs"),
        include_str!("../resources.rs"),
        include_str!("../collect.rs"),
        include_str!("../deploy/attempt.rs"),
        include_str!("../../../provable_judgement/src/recheck.rs"),
    ]
    .concat()
    .split_whitespace()
    .collect();
    // A deployment's command is seen before its step's record is begun.
    let ways = ["record.observe(\"", "output.insert(\""];
    let named = ways.iter().flat_map(|way| code.split(way).skip(1));
    let written: BTreeSet<&str> = named.filter_map(|rest| rest.split('"').next()).collect();
    assert!(written.len() > 40, "{written:?}");
    for name in &written {
        assert!(
            described.contains(&format!("`{name}`")),
            "output.{name} is not described"
        );
    }
    let begun: BTreeSet<&str> = described
        .lines()
        .filter_map(|line| line.trim().strip_prefix("/// - "))
        .filter_map(|line| line.split(':').next())
        .flat_map(|names| names.split('`').skip(1).step_by(2))
        .collect();
    let unwritten: Vec<_> = begun.difference(&written).collect();
    assert!(unwritten.is_empty(), "described and never written: {unwritten:?}");
}

/// Every line of the usage text is read as it is written, with all its options; and with one
/// more that it does not have, or a command after `--` that it has no use for, it is refused.
/// No option is taken that the text does not name.
#[test]
fn a_command_takes_the_options_of_its_usage_and_no_other() {
    let (_, every) = USAGE.split_once("every command and its options").unwrap();
    let mut read = 0;
    let option = |c: char| c.is_ascii_lowercase() || c == '-';
    let options = words(USAGE, "--", option);
    // Of two or three options that say one thing, each is typed in a turn of its own.
    for turn in 0..3 {
        // The forms of `root` that share a line are typed one by one.
        let root = [
            "root show ID [--socket PATH]",
            "root pending [--socket PATH]",
            "root revoke HOST [--authority NAME] [--routes FILE]",
            "root grant HOST SCOPE [--for SECONDS] [--holder WHO] [--authority NAME] [--routes FILE]",
        ];
        let lines = every.lines().skip(1).filter(|line| {
            !["--help [all", "root pending|", "root approve"]
                .iter()
                .any(|odd| line.contains(odd))
        });
        for whole in lines.chain(root) {
            let line = whole.split(" [the ").next().unwrap().trim();
            let mut said: Vec<&str> = vec![];
            let mut line = line.trim_start_matches("provable ").to_owned();
            while let Some((before, after)) = line.split_once(" | ") {
                let (first, one) = before.rsplit_once('[').unwrap();
                let (others, rest) = after.split_once(']').unwrap();
                let each: Vec<&str> = std::iter::once(one).chain(others.split(" | ")).collect();
                line = format!("{first} {} {rest}", each.get(turn).or(each.last()).unwrap());
            }
            let line = line.replace(['[', ']'], " ").replace("...", " ");
            for word in line.split_whitespace() {
                said.push(match word {
                    "SECONDS" | "N" | "COUNT" | "SIZE" => "1",
                    "NAME=FILE" => "cache=/file",
                    "FORMAT" => "fish",
                    _ if word.contains('|') => word.split('|').next().unwrap(),
                    _ => word,
                });
            }
            // Who watches a run on another system is a program: the collector is Linux's.
            // And one line for a harness takes neither of the options for a prompt.
            let odd = |word: &&str| match word {
                &"--observe" => !cfg!(target_os = "linux"),
                word => *word == "--deferred",
            };
            said.retain(|word| !odd(word));
            let after = said.iter().position(|word| *word == "--").unwrap_or(said.len());
            let typed = |more: &[&str]| {
                let words = [&said[..after], more, &said[after..]].concat();
                crate::asked::read(words.into_iter().map(str::to_owned).collect()).map(|_| ())
            };
            assert_eq!(typed(&[]), Ok(()), "{said:?}");
            let refused = typed(&["--nothing"]).unwrap_err();
            assert!(refused.contains("unexpected \"--nothing\""), "{said:?}: {refused}");
            // A line that says to see another for the rest does not name all it takes.
            if turn == 0 && !whole.contains(" [the ") {
                for other in options.difference(&words(whole, "--", option)) {
                    let flag = USAGE.contains(&format!("{other}]")) || USAGE.contains(&format!("{other} |"));
                    let more = [other.as_str(), "1"];
                    let taken = typed(&more[..if flag { 1 } else { 2 }]);
                    assert!(taken.is_err(), "{said:?} took {other}");
                }
                assert!(
                    whole.contains("-- COMMAND") || typed(&["--", "run"]).is_err(),
                    "{said:?} took a command"
                );
            }
            read += 1;
        }
    }
    assert!(read > 100, "{read} lines were read");
    let code = ASKED.split_once("provable authority endorse NAME").unwrap().1;
    let (taken, named) = (
        words(code, "\"--", option),
        words(&USAGE.replace([' ', '['], "\""), "\"--", option),
    );
    assert_eq!(taken.difference(&named).collect::<Vec<_>>(), Vec::<&String>::new());
}

/// Each command's `--help` describes the options its usage has and no others, each on a line
/// of its own; no usage line is without a command that describes it; and docs/reference.md
/// lists the commands there are.
#[test]
fn a_commands_help_describes_every_option_of_its_usage() {
    let usage = USAGE;
    let option = |c: char| c.is_ascii_lowercase() || c == '-';
    let reference = include_str!("../../../../docs/reference.md");
    let mut listed = std::collections::BTreeSet::new();
    let mut told = 0;
    for (command, text) in crate::help::COMMANDS {
        let lines = crate::help::usage_of(command, usage);
        assert!(!lines.is_empty(), "{command} has no usage");
        told += lines.len();
        // What a line describes is its first word; an option it goes on to name is another's.
        let described: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("  --"))
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        assert_eq!(
            words(&lines.join("\n"), "--", option),
            words(&described.join(" "), "--", option),
            "{command}: its usage against its help"
        );
        assert!(
            text.lines().all(|line| line.len() <= 92),
            "{command}: a line of its help is too long for a terminal"
        );
        let file = command.replace(' ', "_").replace("_--", "_").replace('-', "_");
        assert!(
            include_str!("../help.rs").contains(&format!("include_str!(\"help/{file}.txt\")")),
            "{command}: its text is not in help/{file}.txt"
        );
        listed.insert(format!(
            "| `provable {command}` | [{file}.txt](../crates/provable_cli/src/help/{file}.txt) |"
        ));
    }
    let (_, every) = usage.split_once("every command and its options").unwrap();
    let all = every
        .lines()
        .filter(|line| line.trim_start().starts_with("provable ") && !line.contains("provable --help"))
        .count();
    assert_eq!(told, all, "a line of the usage text is no command's");
    let rows: std::collections::BTreeSet<String> = reference
        .lines()
        .filter(|line| line.starts_with("| `provable ") && line.contains("/src/help/"))
        .map(|line| {
            let cells: Vec<&str> = line.split(" | ").collect();
            format!("{} | {}", cells[0], cells[cells.len() - 1])
        })
        .collect();
    assert_eq!(listed, rows, "the commands against docs/reference.md");
    for (command, runs) in [
        ("show costs", provable_observation::costs::RUNS),
        ("show keys", provable_observation::keys::RUNS),
        ("show signal", provable_observation::signal::RUNS),
    ] {
        let help = crate::help::asked(&typed(&format!("{command} --help")), usage).unwrap();
        assert!(
            help.contains(&format!("newest runs are read. Default: {runs}\n")),
            "{help}"
        );
    }
}

fn typed(words: &str) -> Vec<String> {
    words.split(' ').map(str::to_owned).collect()
}

/// `--help` is answered for the command that says most of what was typed, wherever the flag
/// stands, and is not provable's when it follows `--`.
#[test]
fn help_is_of_the_command_that_was_typed() {
    let first = |asks: &str| {
        let help = crate::help::asked(&typed(asks), USAGE).unwrap_or_else(|| panic!("no help for {asks}"));
        help.lines().nth(1).unwrap().trim().to_owned()
    };
    for (asks, begins) in [
        ("prove --help", "provable prove [--flake DIR]"),
        ("--help prove", "provable prove [--flake DIR]"),
        ("prove --builds --help", "provable prove --builds "),
        ("prove --help --flake there --builds", "provable prove --builds "),
        ("prove --recheck --help", "provable prove [--flake DIR]"),
        ("prove --recheck --budget 9 -h", "provable prove --recheck --budget "),
        ("admit main --only-judge --help", "provable admit --only-judge "),
        ("deploy want app --help", "provable deploy want "),
        ("deploy run app --help", "provable deploy run "),
        ("shell-env --help", "provable shell-env "),
        ("machine turn --help", "provable machine turn "),
        ("machine --help", "provable machine gc "),
        ("show --help", "provable show change "),
    ] {
        assert!(first(asks).starts_with(begins), "{asks}: {}", first(asks));
    }
    // A form's own help is named where the command's is read.
    let prove = crate::help::asked(&typed("prove --help"), USAGE).unwrap();
    assert!(prove.contains("\n  provable prove --builds --help"), "{prove}");
    for not_ours in [
        "run tests -- tool --help",
        "shell -- tool -h",
        "prove tests",
        "nothing --help",
    ] {
        assert_eq!(crate::help::asked(&typed(not_ours), USAGE), None, "{not_ours}");
    }
}

/// docs/reference.md lists exactly the `PROVABLE_` variables and check attributes the code
/// has: one missing from either side fails.
#[test]
fn the_reference_names_every_variable_and_attribute() {
    let reference = include_str!("../../../../docs/reference.md");
    let code = [
        ASKED,
        // The variable a program is given its event channel in is named by the crate it
        // sends with.
        include_str!("../../../provable_events/src/lib.rs"),
        include_str!("../check.rs"),
        include_str!("../prepared.rs"),
        include_str!("../run.rs"),
        include_str!("../shell.rs"),
        include_str!("../hook.rs"),
        include_str!("../../../provable_computation/src/cache.rs"),
        include_str!("../binary_cache.rs"),
        include_str!("../nix.rs"),
        include_str!("../deploy.rs"),
        include_str!("../hold.rs"),
        include_str!("../../../provable_computation/src/confine.rs"),
        include_str!("../machine.rs"),
        include_str!("../recheck.rs"),
        include_str!("../../../provable_effect/src/service.rs"),
        // The variables the collector's programs for the kernel are compiled with.
        include_str!("../../../provable_collector/build.rs"),
    ]
    .concat();
    let variable = |c: char| c.is_ascii_uppercase() || c == '_';

    // Every variable the code names is documented; every documented one is named somewhere,
    // the test-only one in these tests.
    let mut named = words(&code, "PROVABLE_", variable);
    named.extend(words(TESTS, "PROVABLE_TEST_", variable));
    let documented = words(reference, "PROVABLE_", variable);
    assert_eq!(
        named, documented,
        "PROVABLE_ variables in the code against docs/reference.md"
    );

    let nix = include_str!("../nix.rs");
    let declared = include_str!("../../../provable_judgement/src/declared.rs");
    let apply = &nix[nix.find("const APPLY").unwrap()..];
    let apply = &apply[apply.find("check = held").unwrap()..apply.find("\n);").unwrap()];
    let attributes: std::collections::BTreeSet<String> = words(apply, "check.", |c| c.is_ascii_alphabetic())
        .into_iter()
        .map(|w| w.trim_start_matches("check.").to_owned())
        .collect();
    assert_eq!(attributes.len(), 25, "{attributes:?}");
    // What a check may declare is exactly what is read of it.
    let held = include_str!("../../../../nix/check.nix");
    let known = &held[held.find("known = [").unwrap()..];
    let known: std::collections::BTreeSet<String> = known[..known.find("];").unwrap()]
        .split('"')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect();
    assert_eq!(
        attributes, known,
        "check attributes read by the evaluation against nix/check.nix"
    );
    let table = &reference[reference.find("### Checks").unwrap()..reference.find("### Builds").unwrap()];
    let rows: std::collections::BTreeSet<String> = table
        .lines()
        .filter_map(|l| l.strip_prefix("| `"))
        .filter_map(|l| l.split('`').next())
        .map(str::to_owned)
        .collect();
    assert_eq!(
        attributes, rows,
        "check attributes read by the evaluation against docs/reference.md"
    );

    // The build attributes the evaluation reads are the rows of the Builds table.
    let builds = &nix[nix.find("const BUILDS").unwrap()..];
    let builds = &builds[..builds.find("\"#;").unwrap()];
    let table = &reference[reference.find("### Builds").unwrap()..reference.find("### Targets").unwrap()];
    let rows: Vec<&str> = table
        .lines()
        .filter_map(|l| l.strip_prefix("| `"))
        .filter_map(|l| l.split('`').next())
        .collect();
    assert_eq!(
        rows,
        [
            "provable.builds.<system>.<name>",
            "provable.binaryCache.url",
            "provable.binaryCache.publicKeys",
            "provable.binaryCache.substituter",
            "provable.binaryCache.readAuthority",
            "provable.binaryCache.writeAuthority",
            "provable.binaryCache.signAuthority",
            "provable.binaryCache.uncompressed"
        ]
    );
    assert!(builds.contains(".builds.${system}") && builds.contains("provable.binaryCache"));
    assert!(declared.contains("pub url: Option<String>") && declared.contains("rename = \"publicKeys\""));

    // A target's attributes are the fields of `Target`, read from provable.targets.
    let table = &reference[reference.find("### Targets").unwrap()..reference.find("### Sessions").unwrap()];
    let rows: Vec<&str> = table
        .lines()
        .filter_map(|l| l.strip_prefix("| `"))
        .filter_map(|l| l.split('`').next())
        .collect();
    assert_eq!(
        rows,
        [
            "provable.project",
            "provable.targets.<name>.systems",
            "provable.targets.<name>.except.<system>.<check>",
            "provable.targets.<name>.builds.<system>",
            "provable.targets.<name>.channel.<system>",
            "provable.targets.<name>.channelRemote",
            "provable.targets.<name>.channelKeys",
            "provable.targets.<name>.channelAuthority",
            "provable.targets.<name>.channelCosigner",
            "provable.targets.<name>.channelSource",
            "provable.targets.<name>.wait",
            "provable.targets.<name>.land",
            "provable.targets.<name>.on.branch",
            "provable.targets.<name>.requireConfined",
            "provable.targets.<name>.requireEndorsed",
            "provable.targets.<name>.claims",
            "provable.targets.<name>.passKeys",
            "provable.targets.<name>.passAuthority"
        ]
    );
    assert!(declared.contains("rename = \"channelRemote\"") && declared.contains("rename = \"channelSource\""));
    assert!(
        declared.contains("pub wait: Option<u64>")
            && declared.contains("pub land: Option<Land>")
            && declared.contains("pub claims: Option<ClaimsRequired>")
    );
    let target = &declared[declared.find("pub struct Target").unwrap()..];
    let target = &target[..target.find('}').unwrap()];
    assert!(
        target.contains("pub systems:")
            && target.contains("pub except:")
            && target.contains("pub builds:")
            && target.contains("pub channel:")
    );
    assert!(nix.contains("provable.targets or { }") && nix.contains("project = provable.project or null"));

    // A session's one attribute is read from provable.homes.
    let table = &reference[reference.find("### Sessions").unwrap()..reference.find("## Files").unwrap()];
    let rows: Vec<&str> = table
        .lines()
        .filter_map(|l| l.strip_prefix("| `"))
        .filter_map(|l| l.split('`').next())
        .collect();
    assert_eq!(
        rows,
        [
            "provable.homes",
            "provable.underHome",
            "provable.checkedBy",
            "provable.requireConfined",
            "provable.takes.<input>.also",
            "provable.takes.<input>.crates",
            "provable.thenRecheck",
            "provable.differs.rust"
        ]
    );
    assert!(nix.contains(".provable or {{ }}).takes or {{ }})"));
    assert!(declared.contains("pub also: Vec<String>") && declared.contains("pub crates: bool"));
    assert!(nix.contains("thenRecheck = declared.thenRecheck or false"));
    assert!(nix.contains("declared.homes or [ ]") && nix.contains("declared.underHome or {{ }}"));

    // And all a flake may declare is somewhere there.
    let known = &nix[nix.find("const DECLARED").unwrap()..];
    let known = &known[known.find("known = [").unwrap()..known.find("];").unwrap()];
    for name in known.split('"').skip(1).step_by(2) {
        assert!(
            [".", "`"]
                .iter()
                .any(|end| reference.contains(&format!("`provable.{name}{end}"))),
            "provable.{name} is not in docs/reference.md"
        );
    }
}

/// The front pages say what the code does. The README names every command the usage text
/// has, and no other; SECURITY.md names every word the code writes for how a step was
/// confined, what its network was and what it could read, and no other in those lists.
#[test]
fn the_front_pages_name_the_commands_and_the_confinement_the_code_has() {
    use std::collections::BTreeSet;
    // A machine's upkeep command is named by the word after `machine`, which is one too.
    let commands: BTreeSet<&str> = USAGE
        .lines()
        .filter_map(|line| line.split_once("provable ").map(|(_, rest)| rest))
        .flat_map(|rest| {
            let mut words = rest.split_whitespace();
            let first = words.next();
            first
                .into_iter()
                .chain(words.next().filter(|_| first == Some("machine")))
        })
        .filter(|word| !word.starts_with('-'))
        .collect();
    assert!(commands.contains("prove") && commands.contains("take"), "{commands:?}");
    // Read when the test runs, not when it is built: a change to a front page then runs
    // the tests again and builds nothing.
    let root = Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("Cargo and nextest set it when a test runs"))
        .join("../..");
    let readme = fs::read_to_string(root.join("README.md")).unwrap();
    let security = fs::read_to_string(root.join("SECURITY.md")).unwrap();
    let (readme, security) = (readme.as_str(), security.as_str());
    let opening = &readme[readme.find("Built today").unwrap()..readme.find("Designed and not built").unwrap()];
    // Commands are named in the lines' parentheses: `provable prove`, `run`, …
    let named: BTreeSet<&str> = opening
        .split('(')
        .skip(1)
        .filter_map(|part| part.split(')').next())
        .flat_map(|inside| inside.split('`'))
        .map(|word| word.trim_start_matches("provable "))
        .filter(|word| !word.is_empty() && word.chars().all(|c| c.is_ascii_lowercase() || c == '-'))
        .collect();
    assert_eq!(named, commands, "the README's opening against the usage text");

    let confine = include_str!("../../../provable_computation/src/confine.rs");
    let said = |field: &str| -> BTreeSet<&str> {
        // "`output.<field>` is `a`, `b` or `c`", to the end of its clause, which may be
        // on the next line: the words in code style there.
        let begins = format!("`output.{field}` is");
        let from = security
            .find(&begins)
            .unwrap_or_else(|| panic!("SECURITY.md does not say what output.{field} is"));
        let clause = &security[from + begins.len()..];
        let clause = &clause[..clause.find([';', '.']).unwrap()];
        clause.split('`').skip(1).step_by(2).collect()
    };
    let written = |function: &str| -> BTreeSet<&str> {
        let body = &confine[confine.find(&format!("pub fn {function}(")).unwrap()..];
        let body = &body[..body.find("\n    }\n").unwrap()];
        body.split("Some(\"")
            .skip(1)
            .filter_map(|rest| rest.split('"').next())
            .collect()
    };
    assert_eq!(said("confined"), written("by"));
    assert_eq!(said("network"), written("network"));
    assert_eq!(said("reads"), written("reads"));
}
