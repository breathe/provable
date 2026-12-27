//! What `provable --help` and `provable COMMAND --help` say. A command's help is its usage
//! lines, then its own text, one file for each command in `help/`. That text is where the
//! command and each of its options are described; docs/reference.md only lists them.

/// Each command: the words that name it, and its text. A form that a flag selects
/// (`prove --builds`) is a command of its own here, named with the flag.
pub const COMMANDS: &[(&str, &str)] = &[
    ("prove", include_str!("help/prove.txt")),
    ("prove --builds", include_str!("help/prove_builds.txt")),
    ("prove --due", include_str!("help/prove_due.txt")),
    (
        "prove --recheck --budget",
        include_str!("help/prove_recheck_budget.txt"),
    ),
    ("admit", include_str!("help/admit.txt")),
    ("admit --only-judge", include_str!("help/admit_only_judge.txt")),
    ("admit --due", include_str!("help/admit_due.txt")),
    ("take", include_str!("help/take.txt")),
    ("gate", include_str!("help/gate.txt")),
    ("deploy", include_str!("help/deploy.txt")),
    ("deploy want", include_str!("help/deploy_want.txt")),
    ("status", include_str!("help/status.txt")),
    ("converge", include_str!("help/converge.txt")),
    ("show change", include_str!("help/show_change.txt")),
    ("show board", include_str!("help/show_board.txt")),
    ("ask", include_str!("help/ask.txt")),
    ("show due", include_str!("help/show_due.txt")),
    ("show taken", include_str!("help/show_taken.txt")),
    ("show costs", include_str!("help/show_costs.txt")),
    ("show keys", include_str!("help/show_keys.txt")),
    ("show signal", include_str!("help/show_signal.txt")),
    ("show evidence", include_str!("help/show_evidence.txt")),
    ("show run", include_str!("help/show_run.txt")),
    ("show attempt", include_str!("help/show_attempt.txt")),
    ("sample", include_str!("help/sample.txt")),
    (GUIDE_DOCS, include_str!("help/guide_docs.txt")),
    ("run", include_str!("help/run.txt")),
    ("update", include_str!("help/update.txt")),
    ("shell", include_str!("help/shell.txt")),
    ("shell-env", include_str!("help/shell_env.txt")),
    ("shell-hook", include_str!("help/shell_hook.txt")),
    ("authority", include_str!("help/authority.txt")),
    ("root", include_str!("help/root.txt")),
    ("mark", include_str!("help/mark.txt")),
    ("machine answer", include_str!("help/machine_answer.txt")),
    ("machine command", include_str!("help/machine_command.txt")),
    ("machine gc", include_str!("help/machine_gc.txt")),
    ("machine hint", include_str!("help/machine_hint.txt")),
    ("machine service", include_str!("help/machine_service.txt")),
    ("machine turn", include_str!("help/machine_turn.txt")),
];

/// The command whose own text is all it says: the rules a repository's documents keep.
const GUIDE_DOCS: &str = "guide docs";

/// What `provable guide docs` prints.
pub fn guide_docs() -> &'static str {
    let (_, text) = COMMANDS
        .iter()
        .find(|(command, _)| *command == GUIDE_DOCS)
        .expect("it is listed");
    text.trim_end()
}

/// The line of the usage text that parts what a person types from every command there is.
const EVERY: &str = "every command and its options";

/// The words of what was typed that are provable's own: those after `--` are another
/// program's.
fn own(typed: &[String]) -> Vec<&str> {
    typed
        .iter()
        .map(String::as_str)
        .take_while(|word| *word != "--")
        .collect()
}

/// The command `typed` names: its words come first, its flags anywhere. Of several, the one
/// that says most: `prove --builds` before `prove`.
fn named(typed: &[&str]) -> Option<(&'static str, &'static str)> {
    COMMANDS
        .iter()
        .filter(|(command, _)| {
            let (flags, words): (Vec<&str>, Vec<&str>) = command.split(' ').partition(|word| word.starts_with("--"));
            typed.starts_with(&words) && flags.iter().all(|flag| typed.contains(flag))
        })
        .max_by_key(|(command, _)| command.split(' ').count())
        .copied()
}

/// The lines of `usage` that are `command`'s: those that name it and no longer one.
pub fn usage_of<'a>(command: &str, usage: &'a str) -> Vec<&'a str> {
    let (_, every) = usage.split_once(EVERY).expect("the usage text has both parts");
    every
        .lines()
        .filter(|line| {
            let words: Vec<&str> = line.split_whitespace().skip(1).collect();
            named(&words).is_some_and(|(named, _)| named == command)
        })
        .collect()
}

/// The lines of `usage` for the word that several commands begin with (`show`, `machine`).
fn usage_under<'a>(word: &str, usage: &'a str) -> Vec<&'a str> {
    usage
        .lines()
        .filter(|line| line.split_whitespace().take(2).eq(["provable", word]))
        .collect()
}

/// What a person types, and how to see the rest.
fn overview(usage: &str) -> String {
    let (person, _) = usage.split_once(EVERY).expect("the usage text has both parts");
    format!(
        "{person}what a machine's jobs run: provable machine --help\n\
         what one command does, and its options: provable COMMAND --help\n\
         every command: provable --help all"
    )
}

/// The help that was `typed` for, from `usage`: a command's, every command's, or what a
/// person types. None when it asks for none, or of a word that is no command.
pub fn asked(typed: &[String], usage: &str) -> Option<String> {
    let own = own(typed);
    let (asks, words): (Vec<&str>, Vec<&str>) = own.iter().partition(|word| matches!(**word, "-h" | "--help"));
    if asks.is_empty() {
        return None;
    }
    if let Some((command, text)) = named(&words) {
        let forms: String = COMMANDS
            .iter()
            .filter(|(other, _)| other.starts_with(&format!("{command} ")))
            .map(|(other, _)| format!("\n  provable {other} --help"))
            .collect();
        let also = match forms.is_empty() {
            true => String::new(),
            false => format!("\n\nSee also:{forms}"),
        };
        let lines = usage_of(command, usage).join("\n");
        return Some(format!("usage:\n{lines}\n\n{}{also}", text.trim_end()));
    }
    match words[..] {
        [] => Some(overview(usage)),
        ["all"] => Some(usage.to_owned()),
        [word, ..] => Some(usage_under(word, usage))
            .filter(|lines| !lines.is_empty())
            .map(|lines| format!("usage:\n{}", lines.join("\n"))),
    }
}

/// As much of `usage` as bears on what was `typed` wrongly: that command's lines, or what a
/// person types when it names none.
pub fn refused(typed: &[String], usage: &str) -> String {
    let own = own(typed);
    if let Some((command, _)) = named(&own) {
        let lines = usage_of(command, usage).join("\n");
        return format!("usage:\n{lines}\nprovable {command} --help describes it");
    }
    match own.first().map(|word| usage_under(word, usage)) {
        Some(lines) if !lines.is_empty() => format!("usage:\n{}", lines.join("\n")),
        _ => overview(usage),
    }
}
