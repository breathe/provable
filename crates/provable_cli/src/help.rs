//! What `provable COMMAND --help` says: the command's usage lines, then its own text, which
//! is beside the code that carries it out. That text is where the command and each of its
//! options are described; docs/reference.md only lists them.

/// Each command that describes itself: the words that name it, and its text. A form that a
/// flag selects (`prove --builds`) is a command of its own here, named with the flag.
pub const COMMANDS: &[(&str, &str)] = &[("show costs", crate::costs::HELP)];

/// The line of the usage text after which every command is listed with its options.
const EVERY: &str = "every command and its options";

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

/// The help asked for by what was `typed`, when it asks for a command's here: its lines of
/// `usage`, its text and its other forms. A `--help` after `--` is another program's.
pub fn asked(typed: &[String], usage: &str) -> Option<String> {
    let own = typed.split(|word| word == "--").next()?;
    let (asks, words): (Vec<&str>, Vec<&str>) = own
        .iter()
        .map(String::as_str)
        .partition(|word| matches!(*word, "-h" | "--help"));
    let (command, text) = named(&words).filter(|_| !asks.is_empty())?;
    let mut help = format!("usage:\n{}\n\n{text}", usage_of(command, usage).join("\n"));
    let forms: Vec<String> = COMMANDS
        .iter()
        .filter(|(other, _)| other.starts_with(&format!("{command} ")))
        .map(|(other, _)| format!("\n  provable {other} --help"))
        .collect();
    if !forms.is_empty() {
        help.push_str(&format!("\n\nSee also:{}", forms.concat()));
    }
    Some(help)
}

/// The lines of `usage` that are `command`'s: those that name it and no longer one.
pub fn usage_of<'a>(command: &str, usage: &'a str) -> Vec<&'a str> {
    let every = usage.split_once(EVERY).map_or(usage, |(_, every)| every);
    every
        .lines()
        .filter(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            words.first() == Some(&"provable") && named(&words[1..]).is_some_and(|(named, _)| named == command)
        })
        .collect()
}
