//! A Rust file's own tests: the `#[cfg(test)]` modules written inline at its top level
//! (`#[cfg(test)] mod tests { … }`), told from the code around them, so that red can take a
//! fix's tests and leave the fix's code (docs/design.md, A change says what it is).
//!
//! Red runs a fix's tests against the parent's code. A test in a file of its own is taken
//! whole; a test written in the same file as its code cannot be, since the file holds the
//! fix too. What is taken is then the parent's file with its test modules replaced by the
//! commit's ([`splice`]).
//!
//! The file is read only as far as that needs: comments, string and character literals
//! (raw ones too) are passed over so that a brace inside one is not counted, and an item at
//! the top level whose attributes include `#[cfg(test)]` and which is `mod NAME { … }` is a
//! test module, from its first attribute to its closing brace. A test module inside another
//! module is not looked for.

use std::ops::Range;

/// A test module of a file: its name, and where it is, from its first attribute to its
/// closing brace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    pub span: Range<usize>,
}

/// What the file is made of, as far as finding its test modules needs.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// An identifier or keyword, and where it is.
    Word(String, Range<usize>),
    /// A punctuation character, and where it is.
    Mark(char, usize),
    /// A literal: a string, a character, a number's part.
    Literal,
}

/// The tokens of `source`, comments left out. A file that does not lex (a string that never
/// ends) gives what was read up to there.
fn tokens(source: &str) -> Vec<Token> {
    let chars: Vec<(usize, char)> = source.char_indices().collect();
    let at = |i: usize| chars.get(i).map(|(_, c)| *c);
    let offset = |i: usize| chars.get(i).map_or(source.len(), |(o, _)| *o);
    let word_char = |c: char| c == '_' || c.is_alphanumeric();
    let mut tokens = vec![];
    let mut i = 0;
    while let Some(c) = at(i) {
        match c {
            c if c.is_whitespace() => i += 1,
            '/' if at(i + 1) == Some('/') => {
                while at(i).is_some_and(|c| c != '\n') {
                    i += 1;
                }
            }
            '/' if at(i + 1) == Some('*') => {
                let mut depth = 0;
                while let Some(c) = at(i) {
                    if c == '/' && at(i + 1) == Some('*') {
                        depth += 1;
                        i += 2;
                    } else if c == '*' && at(i + 1) == Some('/') {
                        depth -= 1;
                        i += 2;
                        if depth == 0 {
                            break;
                        }
                    } else {
                        i += 1;
                    }
                }
            }
            '"' => {
                i = past_string(&chars, i + 1);
                tokens.push(Token::Literal);
            }
            '\'' => {
                // A character literal (`'x'`, `'\n'`, `'\u{1F600}'`), or a lifetime (`'a`).
                if at(i + 1) == Some('\\') {
                    i += 2;
                    while at(i).is_some_and(|c| c != '\'') {
                        i += 1;
                    }
                    i += 1;
                    tokens.push(Token::Literal);
                } else if at(i + 2) == Some('\'') {
                    i += 3;
                    tokens.push(Token::Literal);
                } else {
                    i += 1;
                }
            }
            c if word_char(c) => {
                let start = i;
                while at(i).is_some_and(word_char) {
                    i += 1;
                }
                let word: String = chars[start..i].iter().map(|(_, c)| c).collect();
                // A prefixed string: `b"…"`, `c"…"`, or a raw one, `r"…"`, `r#"…"#`, `br#"…"#`.
                let raw = matches!(word.as_str(), "r" | "br" | "cr");
                if raw && matches!(at(i), Some('"' | '#')) {
                    let mut hashes = 0;
                    while at(i + hashes) == Some('#') {
                        hashes += 1;
                    }
                    if at(i + hashes) == Some('"') {
                        i += hashes + 1;
                        loop {
                            match at(i) {
                                None => break,
                                Some('"') if (1..=hashes).all(|h| at(i + h) == Some('#')) => {
                                    i += hashes + 1;
                                    break;
                                }
                                _ => i += 1,
                            }
                        }
                        tokens.push(Token::Literal);
                        continue;
                    }
                }
                if matches!(word.as_str(), "b" | "c") && at(i) == Some('"') {
                    i = past_string(&chars, i + 1);
                    tokens.push(Token::Literal);
                    continue;
                }
                if word == "b" && at(i) == Some('\'') {
                    // A byte: `b'x'`, `b'\n'`, `b'\''`.
                    i += 1;
                    if at(i) == Some('\\') {
                        i += 2;
                    } else {
                        i += 1;
                    }
                    while at(i).is_some_and(|c| c != '\'') {
                        i += 1;
                    }
                    i += 1;
                    tokens.push(Token::Literal);
                    continue;
                }
                match word.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    true => tokens.push(Token::Literal),
                    false => tokens.push(Token::Word(word, offset(start)..offset(i))),
                }
            }
            c => {
                tokens.push(Token::Mark(c, offset(i)));
                i += 1;
            }
        }
    }
    tokens
}

/// Where a string whose opening quote is just before `i` ends: past its closing quote.
fn past_string(chars: &[(usize, char)], mut i: usize) -> usize {
    while let Some((_, c)) = chars.get(i) {
        match c {
            '\\' => i += 2,
            '"' => return i + 1,
            _ => i += 1,
        }
    }
    i
}

/// The test modules at the top level of `source`, in the order they are written.
pub fn test_modules(source: &str) -> Vec<Module> {
    let tokens = tokens(source);
    let mut modules = vec![];
    let mut depth = 0usize;
    // At the top level: where the attributes before the next item began, and whether one
    // of them is `cfg(test)`.
    let (mut attributes, mut cfg_test) = (None::<usize>, false);
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            Token::Mark('#', at) if depth == 0 && matches!(tokens.get(i + 1), Some(Token::Mark('[', _))) => {
                // An attribute: its text, without spaces, to its closing bracket.
                let start = *at;
                let mut brackets = 0;
                let mut text = String::new();
                i += 1;
                while let Some(token) = tokens.get(i) {
                    match token {
                        Token::Mark('[', _) => brackets += 1,
                        Token::Mark(']', _) => brackets -= 1,
                        _ => {}
                    }
                    match token {
                        Token::Mark(c, _) => text.push(*c),
                        Token::Word(word, _) => text.push_str(word),
                        Token::Literal => text.push('"'),
                    }
                    i += 1;
                    if brackets == 0 {
                        break;
                    }
                }
                attributes.get_or_insert(start);
                cfg_test |= text == "[cfg(test)]";
                continue;
            }
            Token::Word(word, span) if depth == 0 && word == "mod" || depth == 0 && word == "pub" => {
                let start = attributes.unwrap_or(span.start);
                // `pub`, `pub(crate)`, `pub(in path)` before `mod`.
                let mut j = i;
                if word == "pub" {
                    j += 1;
                    if matches!(tokens.get(j), Some(Token::Mark('(', _))) {
                        while tokens.get(j).is_some_and(|t| !matches!(t, Token::Mark(')', _))) {
                            j += 1;
                        }
                        j += 1;
                    }
                }
                if let (Some(Token::Word(keyword, _)), Some(Token::Word(name, _)), Some(Token::Mark('{', _))) =
                    (tokens.get(j), tokens.get(j + 1), tokens.get(j + 2))
                    && keyword == "mod"
                {
                    // Its body, to the brace that closes it.
                    let mut braces = 0usize;
                    let mut k = j + 2;
                    let mut end = None;
                    while let Some(token) = tokens.get(k) {
                        match token {
                            Token::Mark('{', _) => braces += 1,
                            Token::Mark('}', at) => {
                                braces -= 1;
                                if braces == 0 {
                                    end = Some(at + 1);
                                    break;
                                }
                            }
                            _ => {}
                        }
                        k += 1;
                    }
                    let Some(end) = end else { break };
                    if cfg_test {
                        modules.push(Module {
                            name: name.clone(),
                            span: start..end,
                        });
                    }
                    (attributes, cfg_test) = (None, false);
                    i = k + 1;
                    continue;
                }
                (attributes, cfg_test) = (None, false);
            }
            Token::Mark('{', _) => {
                depth += 1;
                (attributes, cfg_test) = (None, false);
            }
            Token::Mark('}', _) => {
                depth = depth.saturating_sub(1);
                (attributes, cfg_test) = (None, false);
            }
            _ if depth == 0 => (attributes, cfg_test) = (None, false),
            _ => {}
        }
        i += 1;
    }
    modules
}

/// The parent's file `parent` with its test modules replaced by those of the commit's
/// version of it, `commit`: each by its name, one the commit removed taken out, and one it
/// added put at the end. None when there is nothing to take: the commit's test modules are
/// the parent's, word for word, or it has none and the parent none either.
pub fn splice(parent: &str, commit: &str) -> Option<String> {
    let (old, new) = (test_modules(parent), test_modules(commit));
    let text = |source: &str, modules: &[Module]| -> Vec<String> {
        modules.iter().map(|m| source[m.span.clone()].to_owned()).collect()
    };
    if text(parent, &old) == text(commit, &new) {
        return None;
    }
    let mut spliced = String::new();
    let mut from = 0;
    for module in &old {
        spliced.push_str(&parent[from..module.span.start]);
        if let Some(taken) = new.iter().find(|m| m.name == module.name) {
            spliced.push_str(&commit[taken.span.clone()]);
        }
        from = module.span.end;
    }
    spliced.push_str(&parent[from..]);
    for added in new.iter().filter(|m| !old.iter().any(|o| o.name == m.name)) {
        if !spliced.ends_with('\n') {
            spliced.push('\n');
        }
        spliced.push('\n');
        spliced.push_str(&commit[added.span.clone()]);
        spliced.push('\n');
    }
    Some(spliced)
}
