//! What `provable COMMAND --help` says: the command's usage lines, then its own text, which
//! is beside the code that carries it out. That text is where the command and each of its
//! options are described; docs/reference.md only lists them.

/// Each command that describes itself, by the words that name it.
pub const COMMANDS: &[(&str, &str)] = &[("show costs", crate::costs::HELP)];

/// The help asked for by what was `typed`, when it asks for a command's here: its lines of
/// `usage` and its text. A `--help` after `--` is another program's.
pub fn asked(typed: &[String], usage: &str) -> Option<String> {
    let own = typed.split(|word| word == "--").next()?;
    let help = |word: &&String| matches!(word.as_str(), "-h" | "--help");
    own.iter().find(help)?;
    let words: Vec<&str> = own.iter().filter(|word| !help(word)).map(String::as_str).collect();
    let (command, text) = COMMANDS
        .iter()
        .find(|(command, _)| words.starts_with(&command.split(' ').collect::<Vec<_>>()))?;
    Some(format!("usage:\n{}\n\n{text}", usage_of(command, usage).join("\n")))
}

/// The lines of `usage` that are `command`'s.
pub fn usage_of<'a>(command: &str, usage: &'a str) -> Vec<&'a str> {
    let begins = format!("provable {command} ");
    usage
        .lines()
        .filter(|line| format!("{} ", line.trim()).starts_with(&begins))
        .collect()
}
