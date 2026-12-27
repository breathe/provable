//! What was typed after a command's name, and how its options are taken from it: each by its
//! name, in any order, until only the command's own words are left. An option no one took is
//! then a word that begins with `-`, and refuses the command.

use std::fmt::Display;
use std::path::PathBuf;

pub struct Given {
    /// The command, as a refusal names it.
    command: String,
    typed: Vec<String>,
    /// What followed `--`: another program's, until it is asked for.
    after: Option<Vec<String>>,
}

impl Given {
    pub fn new(command: &str, mut typed: Vec<String>) -> Given {
        let after = typed.iter().position(|word| word == "--").map(|at| {
            let after = typed.split_off(at + 1);
            typed.pop();
            after
        });
        Given {
            command: command.to_owned(),
            typed,
            after,
        }
    }

    /// The same words, given to the form of the command that an option chose.
    pub fn named(self, command: &str) -> Given {
        Given {
            command: command.to_owned(),
            ..self
        }
    }

    /// Why the command is refused.
    pub fn wrong(&self, why: impl Display) -> String {
        format!("provable {}: {why}", self.command)
    }

    /// What the command does not go without.
    pub fn need<T>(&self, found: Option<T>, what: &str) -> Result<T, String> {
        found.ok_or_else(|| self.wrong(format!("it needs {what}")))
    }

    /// The words not taken yet.
    pub fn typed(&self) -> Vec<String> {
        self.typed.clone()
    }

    /// The word a command begins with, which names one of several under it, and what was
    /// typed for that one.
    pub fn under(mut self) -> (String, Given) {
        let word = match self.typed.first() {
            Some(word) if !word.starts_with('-') => self.typed.remove(0),
            _ => return (String::new(), self),
        };
        let command = format!("{} {word}", self.command);
        (word, self.named(&command))
    }

    /// Whether `name` was typed, which takes no value.
    pub fn flag(&mut self, name: &str) -> bool {
        let before = self.typed.len();
        self.typed.retain(|word| word != name);
        self.typed.len() < before
    }

    /// Every value `name` was typed with. An option's name is no value, so an option typed
    /// without one is refused and does not take the next option for it.
    pub fn all(&mut self, name: &str) -> Result<Vec<String>, String> {
        let mut values = vec![];
        while let Some(at) = self.typed.iter().position(|word| word == name) {
            if self.typed.get(at + 1).is_none_or(|value| value.starts_with("--")) {
                return Err(self.wrong(format!("{name} needs a value")));
            }
            values.push(self.typed.remove(at + 1));
            self.typed.remove(at);
        }
        Ok(values)
    }

    /// The last value `name` was typed with.
    pub fn text(&mut self, name: &str) -> Result<Option<String>, String> {
        Ok(self.all(name)?.pop())
    }

    /// That, or `usual` when `name` was not typed.
    pub fn text_or(&mut self, name: &str, usual: &str) -> Result<String, String> {
        Ok(self.text(name)?.unwrap_or_else(|| usual.to_owned()))
    }

    /// The value of an option the command does not go without.
    pub fn needed(&mut self, name: &str) -> Result<String, String> {
        let value = self.text(name)?;
        self.need(value, name)
    }

    pub fn path(&mut self, name: &str) -> Result<Option<PathBuf>, String> {
        Ok(self.text(name)?.map(PathBuf::from))
    }

    /// The value of `name` as `read` reads it, or a refusal that says it takes `what`.
    fn read<T>(&mut self, name: &str, what: &str, read: impl Fn(&str) -> Option<T>) -> Result<Option<T>, String> {
        let Some(value) = self.text(name)? else {
            return Ok(None);
        };
        match read(&value) {
            None => Err(self.wrong(format!("{name} takes {what}, not {value:?}"))),
            read => Ok(read),
        }
    }

    pub fn number(&mut self, name: &str) -> Result<Option<usize>, String> {
        self.read(name, "a number", |value| value.parse().ok())
    }

    pub fn above_zero(&mut self, name: &str) -> Result<Option<usize>, String> {
        self.read(name, "a number above 0", |value| {
            value.parse().ok().filter(|number| *number > 0)
        })
    }

    pub fn seconds(&mut self, name: &str) -> Result<Option<u64>, String> {
        self.read(name, "a number of seconds", |value| value.parse().ok())
    }

    /// Bytes, with an optional K, M, G or T (powers of 1024).
    pub fn size(&mut self, name: &str) -> Result<Option<u64>, String> {
        self.read(name, "bytes, or a number with K, M, G or T", |value| {
            let (digits, shift) = match value.char_indices().last()? {
                (at, 'K') => (&value[..at], 10),
                (at, 'M') => (&value[..at], 20),
                (at, 'G') => (&value[..at], 30),
                (at, 'T') => (&value[..at], 40),
                _ => (value, 0),
            };
            digits.parse::<u64>().ok()?.checked_mul(1 << shift)
        })
    }

    /// The command that followed `--`, if one did.
    pub fn after(&mut self) -> Result<Option<Vec<String>>, String> {
        match self.after.take() {
            Some(command) if command.is_empty() => Err(self.wrong("-- needs a command")),
            command => Ok(command),
        }
    }

    /// Give up the words from each `name` on, one part for each, so that what follows it is
    /// read as said of it.
    pub fn parts(&mut self, name: &str) -> Vec<Given> {
        let mut parts = vec![];
        while let Some(at) = self.typed.iter().rposition(|word| word == name) {
            parts.push(Given {
                command: self.command.clone(),
                typed: self.typed.split_off(at),
                after: None,
            });
        }
        parts.reverse();
        parts
    }

    /// Take back what a part had that was not said of it.
    pub fn take_back(&mut self, part: Given) {
        self.typed.extend(part.typed);
    }

    /// What is left once every option was taken: the command's own words.
    pub fn words(self) -> Result<Vec<String>, String> {
        let after = self.after.as_ref().map(|_| "--");
        match self
            .typed
            .iter()
            .map(String::as_str)
            .find(|word| word.starts_with('-'))
            .or(after)
        {
            Some(word) => Err(self.wrong(format!("unexpected {word:?}"))),
            None => Ok(self.typed),
        }
    }

    /// The command's own words when it has exactly these many; `takes` says what they are.
    pub fn exactly<const N: usize>(self, takes: &str) -> Result<[String; N], String> {
        let wrong = self.wrong(format!("it takes {takes}"));
        self.words()?.try_into().map_err(|_| wrong)
    }

    /// The command's first word, which it does not go without, and the rest; `what` says what
    /// the first is.
    pub fn one_and_more(self, what: &str) -> Result<(String, Vec<String>), String> {
        let wrong = self.wrong(format!("it needs {what}"));
        let mut words = self.words()?.into_iter();
        Ok((words.next().ok_or(wrong)?, words.collect()))
    }

    /// The command's own word when it has one and no other; `takes` says what it is.
    pub fn one(self, takes: &str) -> Result<String, String> {
        self.exactly(takes).map(|[word]| word)
    }

    /// The command's own word, when it may have one: `what`.
    pub fn at_most_one(self, what: &str) -> Result<Option<String>, String> {
        let wrong = self.wrong(format!("it takes one {what} at a time"));
        let mut words = self.words()?.into_iter();
        match (words.next(), words.next()) {
            (_, Some(_)) => Err(wrong),
            (word, None) => Ok(word),
        }
    }

    /// Refuse any word that is left.
    pub fn nothing_more(self) -> Result<(), String> {
        let wrong = |word: &str| format!("provable {}: unexpected {word:?}", self.command);
        match self.typed.first() {
            Some(word) => Err(wrong(word)),
            None if self.after.is_some() => Err(wrong("--")),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Given;

    fn given(typed: &str) -> Given {
        Given::new("job", typed.split(' ').map(str::to_owned).collect())
    }

    /// Options stand anywhere among a command's words, the last of one given twice counts, and
    /// what follows `--` is none of them.
    #[test]
    fn an_option_is_taken_wherever_it_stands() {
        for typed in [
            "--in a --deep one two -- run --in b",
            "one --in z --in a two --deep -- run --in b",
        ] {
            let mut given = given(typed);
            assert_eq!(given.after().unwrap().unwrap(), ["run", "--in", "b"]);
            assert!(given.flag("--deep") && !given.flag("--deep"));
            assert_eq!(given.text("--in").unwrap().as_deref(), Some("a"));
            assert_eq!(given.words().unwrap(), ["one", "two"]);
        }
    }

    /// An option typed without its value is refused, whichever of the two is taken first: it
    /// does not take the option after it for one.
    #[test]
    fn an_option_is_no_other_options_value() {
        for (first, second) in [("--in", "--deep"), ("--deep", "--in")] {
            let mut given = given("one --in --deep");
            let mut take = |name: &str| match name {
                "--in" => given.text(name).map(|_| ()),
                _ => given.flag(name).then_some(()).ok_or_else(String::new),
            };
            assert_eq!(
                take(first).and_then(|()| take(second)),
                Err("provable job: --in needs a value".into())
            );
        }
    }

    /// Words nobody took refuse the command, and so does a command after `--` that it has no
    /// use for.
    #[test]
    fn what_is_left_refuses_the_command() {
        for (typed, why) in [("one --more", "--more"), ("one -- run", "--")] {
            let refused = format!("provable job: unexpected {why:?}");
            assert_eq!(given(typed).words(), Err(refused.clone()));
            let mut given = given(typed);
            given.typed.remove(0);
            assert_eq!(given.nothing_more(), Err(refused));
        }
    }
}
