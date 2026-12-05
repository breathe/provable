//! What a test's check runs: a program of provable's own, told what to do in steps.
//!
//! A test needs commands for the checks it declares: one that passes, one that fails with a
//! status, one that reads its inputs and its environment and says what it found, one that
//! leaves a process behind. A shell script does these with whatever tools a machine has
//! where the script expects them, swallows an error unless told not to, and can wait for
//! good on a tool that is missing. This program does them itself and uses nothing of the
//! machine's.
//!
//! It is copied under the name a test gives it and reads the steps from the file beside
//! that copy (`<program>.steps`), one step on a line, so a test declares a check's command
//! as it would a script's: the program, then any words the test wants it to see as
//! arguments. The steps run in order. One that does not hold ends the program with status
//! 1, saying which step and what it found; `exit` ends it with the status given; after the
//! last step it ends with 0. It is not part of the provable package.
//!
//! In a step's words, `$NAME` or `${NAME}` is the variable of that name and `$1`, `$2`, …
//! the program's arguments; one that is not set is empty.
//!
//! | Step | What it does |
//! |---|---|
//! | `say TEXT` | Writes the text and a new line to standard output. |
//! | `warn TEXT` | The same to standard error. |
//! | `exit STATUS` | Ends with that status. |
//! | `write FILE TEXT` | Makes the file hold the text and a new line. |
//! | `append FILE TEXT` | Adds the text and a new line to the file. |
//! | `is LEFT RIGHT` | Holds when the two words are equal. |
//! | `empty WORD` | Holds when the word is empty (a variable that is not set). |
//! | `file FILE holds TEXT` | Holds when the file's first line is the text. |
//! | `file FILE exists` / `file FILE absent` | Holds when there is, or is not, such a file or folder. |
//! | `same FILE FILE` | Holds when both name one file or folder. |
//! | `remove-folder FOLDER` | Removes an empty folder. |
//! | `sleep SECONDS` | Waits. |
//! | `leave SECONDS` | Starts this program again to wait that long, does not wait for it, and says `pid N`. |

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

/// `word` with each `$NAME`, `${NAME}` and `$N` replaced.
fn expanded(word: &str, arguments: &[String]) -> String {
    let mut out = String::new();
    let mut rest = word;
    while let Some(at) = rest.find('$') {
        out.push_str(&rest[..at]);
        rest = &rest[at + 1..];
        let (name, after) = match rest.strip_prefix('{') {
            Some(braced) => match braced.find('}') {
                Some(end) => (&braced[..end], &braced[end + 1..]),
                None => ("", rest),
            },
            None => {
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                (&rest[..end], &rest[end..])
            }
        };
        if name.is_empty() {
            out.push('$');
        } else if let Ok(position) = name.parse::<usize>() {
            out.push_str(arguments.get(position).map(String::as_str).unwrap_or_default());
        } else {
            out.push_str(&std::env::var(name).unwrap_or_default());
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

/// One step: `Ok(Some(status))` ends the program, `Err` says what did not hold.
fn step(line: &str, arguments: &[String]) -> Result<Option<u8>, String> {
    let words: Vec<String> = line.split_whitespace().map(|word| expanded(word, arguments)).collect();
    let text = |from: usize| words.get(from..).unwrap_or_default().join(" ");
    let word = |at: usize| words.get(at).cloned().unwrap_or_default();
    let io = |what: &str, error: std::io::Error| format!("{what}: {error}");
    match words.first().map(String::as_str) {
        None => {}
        Some("say") => println!("{}", text(1)),
        Some("warn") => eprintln!("{}", text(1)),
        Some("exit") => {
            return word(1)
                .parse()
                .map(Some)
                .map_err(|_| format!("exit takes a status, not {:?}", word(1)));
        }
        Some("write") => fs::write(word(1), format!("{}\n", text(2))).map_err(|e| io(&word(1), e))?,
        Some("append") => fs::File::options()
            .create(true)
            .append(true)
            .open(word(1))
            .and_then(|mut file| writeln!(file, "{}", text(2)))
            .map_err(|e| io(&word(1), e))?,
        Some("is") if word(1) == word(2) => {}
        Some("is") => return Err(format!("{:?} is not {:?}", word(1), word(2))),
        Some("empty") if word(1).is_empty() => {}
        Some("empty") => return Err(format!("{:?} is not empty", word(1))),
        Some("file") => match word(2).as_str() {
            "exists" if Path::new(&word(1)).exists() => {}
            "exists" => return Err(format!("{} is not there", word(1))),
            "absent" if !Path::new(&word(1)).exists() => {}
            "absent" => return Err(format!("{} is there", word(1))),
            "holds" => {
                let held = fs::read_to_string(word(1)).map_err(|e| io(&word(1), e))?;
                let first = held.lines().next().unwrap_or_default();
                if first != text(3) {
                    return Err(format!("{} holds {first:?}, not {:?}", word(1), text(3)));
                }
            }
            other => return Err(format!("file takes exists, absent or holds, not {other:?}")),
        },
        Some("same") => {
            let named = |at: usize| fs::canonicalize(word(at)).map_err(|e| io(&word(at), e));
            let (one, other) = (named(1)?, named(2)?);
            if one != other {
                return Err(format!("{} is not {}", one.display(), other.display()));
            }
        }
        Some("remove-folder") => fs::remove_dir(word(1)).map_err(|e| io(&word(1), e))?,
        Some("sleep") => std::thread::sleep(seconds(&word(1))?),
        Some("leave") => {
            seconds(&word(1))?;
            let program = std::env::current_exe().map_err(|e| io("this program", e))?;
            let left = std::process::Command::new(program)
                .args(["--wait", &word(1)])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|e| io("the process to leave", e))?;
            println!("pid {}", left.id());
        }
        Some(other) => return Err(format!("no step is called {other:?}")),
    }
    Ok(None)
}

fn seconds(word: &str) -> Result<Duration, String> {
    word.parse::<f64>()
        .ok()
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .map(Duration::from_secs_f64)
        .ok_or_else(|| format!("{word:?} is not a number of seconds"))
}

fn main() -> ExitCode {
    let arguments: Vec<String> = std::env::args().collect();
    // What `leave` starts: this program, only waiting.
    if arguments.get(1).map(String::as_str) == Some("--wait") {
        return match seconds(arguments.get(2).map(String::as_str).unwrap_or_default()) {
            Ok(long) => {
                std::thread::sleep(long);
                ExitCode::SUCCESS
            }
            Err(why) => {
                eprintln!("test tool: {why}");
                ExitCode::from(2)
            }
        };
    }
    let steps = match std::env::current_exe().map(|program| {
        let mut file = program.into_os_string();
        file.push(".steps");
        file
    }) {
        Ok(file) => match fs::read_to_string(&file) {
            Ok(steps) => steps,
            Err(error) => {
                eprintln!("test tool: its steps {}: {error}", Path::new(&file).display());
                return ExitCode::from(2);
            }
        },
        Err(error) => {
            eprintln!("test tool: this program cannot be named: {error}");
            return ExitCode::from(2);
        }
    };
    for (number, line) in steps.lines().enumerate() {
        match step(line, &arguments) {
            Ok(None) => {}
            Ok(Some(status)) => return ExitCode::from(status),
            Err(why) => {
                eprintln!("test tool: step {} ({}): {why}", number + 1, line.trim());
                return ExitCode::from(1);
            }
        }
    }
    ExitCode::SUCCESS
}
