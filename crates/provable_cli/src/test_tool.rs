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
//! that copy (`<program>.steps`), one line each, so a test declares a check's command as it
//! would a script's: the program, then any words the test wants it to see as arguments.
//! The steps may also be the program's own arguments, after `--steps`, one line to an
//! argument: for a command a flake declares, whose program Nix copies to the store alone.
//!
//! The lines run in order. A step that does not hold ends the program with status 1,
//! saying which line and what it found; `exit` and `fail` end it with the status given;
//! after the last line it ends with 0. It is not part of the provable package.
//!
//! In a step's words, `$NAME` or `${NAME}` is a name a step set (`take`, `parent`, `each`),
//! else the variable of that name, and `$0`, `$1`, … the program and its arguments; one
//! that is not set is empty; `$PID` is the program's own process and `$NOW_MS` the time, in
//! milliseconds since 1970. On a line, `A && B` does B when A held and `A || B` does B
//! when A did not.
//!
//! | Step | What it does |
//! |---|---|
//! | `say TEXT` | Writes the text and a new line to standard output. |
//! | `warn TEXT` | The same to standard error. |
//! | `exit STATUS` | Ends with that status. |
//! | `fail STATUS TEXT` | Writes the text to standard error and ends with that status. |
//! | `write FILE TEXT` | Makes the file hold the text and a new line. |
//! | `link TARGET PATH` | Makes `PATH` a symbolic link to `TARGET`, creating parent folders. |
//! | `append FILE TEXT` | Adds the text and a new line to the file. |
//! | `fill FILE COUNT` | Makes the file hold that many zeros and nothing else. |
//! | `is LEFT RIGHT` | Holds when the two words are equal. |
//! | `differs LEFT RIGHT` | Holds when they are not. |
//! | `starts WORD START` / `ends WORD END` | Holds when the word begins, or ends, with the other. |
//! | `empty WORD` | Holds when the word is empty (a variable that is not set). |
//! | `file FILE holds TEXT` | Holds when the file's first line is the text. |
//! | `file FILE exists` / `file FILE absent` | Holds when there is, or is not, such a file or folder. |
//! | `same FILE FILE` | Holds when both name one file or folder. |
//! | `writable FILE` | Holds when the file can be opened to write. |
//! | `remove-folder FOLDER` | Removes an empty folder. |
//! | `chdir FOLDER` | Makes the folder the working directory. |
//! | `take NAME FILE` | Sets the name to the file's first line. |
//! | `parent NAME PATH` | Sets the name to the folder the path is in. |
//! | `each PATTERN LINE` | Does the rest of the line for each file the pattern names, in order of name, with `it` its path, `name` its name and `stem` its name without what follows the last dot. The pattern is `FOLDER/*` or `*END`. |
//! | `reach tcp HOST:PORT` / `reach unix PATH` | Holds when a connection is made. |
//! | `signal PID` | Asks that process to end. |
//! | `sleep SECONDS` | Waits. |
//! | `await FILE` | Waits until there is such a file or folder, for two minutes at most: what a test does meanwhile may be slow on a busy machine. |
//! | `await-input [COUNT TEXT]` | Waits until its standard input ends, or until that many lines of it have held the text. |
//! | `event KIND [NAME=TEXT \| NAME:=JSON] ...` | Sends an event of that kind on the channel it was given, as a check's command does; holds when it was sent. |
//! | `leave SECONDS` | Starts this program again to wait that long, does not wait for it, and says `pid N`. |

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

/// What the steps have set, and the program with its arguments.
struct Told {
    arguments: Vec<String>,
    names: BTreeMap<String, String>,
}

impl Told {
    /// `word` with each `$NAME`, `${NAME}` and `$N` replaced.
    fn expanded(&self, word: &str) -> String {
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
                out.push_str(self.arguments.get(position).map(String::as_str).unwrap_or_default());
            } else if let Some(set) = self.names.get(name) {
                out.push_str(set);
            } else if name == "PID" {
                out.push_str(&std::process::id().to_string());
            } else if name == "NOW_MS" {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |since| since.as_millis());
                out.push_str(&now.to_string());
            } else {
                out.push_str(&std::env::var(name).unwrap_or_default());
            }
            rest = after;
        }
        out.push_str(rest);
        out
    }

    /// One line: its steps joined by `||` and `&&`. `Ok(Some(status))` ends the program,
    /// `Err` says what did not hold.
    fn line(&mut self, line: &str) -> Result<Option<u8>, String> {
        let line = line.trim();
        // `each` takes the rest of the line as what it repeats.
        if let Some(rest) = line.strip_prefix("each ") {
            let rest = rest.trim();
            let (pattern, body) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            for file in named(&self.expanded(pattern))? {
                let name = file
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let stem = name.rsplit_once('.').map_or(name.clone(), |(stem, _)| stem.to_owned());
                self.names.insert("it".into(), file.display().to_string());
                self.names.insert("name".into(), name);
                self.names.insert("stem".into(), stem);
                if let Some(status) = self.line(body)? {
                    return Ok(Some(status));
                }
            }
            return Ok(None);
        }
        if let Some((first, otherwise)) = line.split_once(" || ") {
            return match self.line(first) {
                Err(_) => self.line(otherwise),
                held => held,
            };
        }
        if let Some((first, then)) = line.split_once(" && ") {
            return match self.line(first)? {
                None => self.line(then),
                ended => Ok(ended),
            };
        }
        self.step(line)
    }

    fn step(&mut self, line: &str) -> Result<Option<u8>, String> {
        let words: Vec<String> = line.split_whitespace().map(|word| self.expanded(word)).collect();
        let text = |from: usize| words.get(from..).unwrap_or_default().join(" ");
        let word = |at: usize| words.get(at).cloned().unwrap_or_default();
        let io = |what: &str, error: std::io::Error| format!("{what}: {error}");
        let status = |at: usize| {
            word(at)
                .parse::<u8>()
                .map_err(|_| format!("{:?} is not a status", word(at)))
        };
        match words.first().map(String::as_str) {
            None => {}
            Some("say") => println!("{}", text(1)),
            Some("warn") => eprintln!("{}", text(1)),
            Some("exit") => return status(1).map(Some),
            Some("fail") => {
                let status = status(1)?;
                eprintln!("{}", text(2));
                return Ok(Some(status));
            }
            Some("write") => fs::write(word(1), format!("{}\n", text(2))).map_err(|e| io(&word(1), e))?,
            Some("append") => fs::File::options()
                .create(true)
                .append(true)
                .open(word(1))
                .and_then(|mut file| writeln!(file, "{}", text(2)))
                .map_err(|e| io(&word(1), e))?,
            Some("fill") => {
                let count: usize = word(2).parse().map_err(|_| format!("{:?} is not a count", word(2)))?;
                fs::write(word(1), "0".repeat(count)).map_err(|e| io(&word(1), e))?
            }
            Some("is") if word(1) == word(2) => {}
            Some("is") => return Err(format!("{:?} is not {:?}", word(1), word(2))),
            Some("differs") if word(1) != word(2) => {}
            Some("differs") => return Err(format!("both are {:?}", word(1))),
            Some("starts") if word(1).starts_with(&word(2)) => {}
            Some("starts") => return Err(format!("{:?} does not start with {:?}", word(1), word(2))),
            Some("ends") if word(1).ends_with(&word(2)) => {}
            Some("ends") => return Err(format!("{:?} does not end with {:?}", word(1), word(2))),
            Some("empty") if word(1).is_empty() => {}
            Some("empty") => return Err(format!("{:?} is not empty", word(1))),
            Some("file") => match word(2).as_str() {
                "exists" if Path::new(&word(1)).exists() => {}
                "exists" => return Err(format!("{} is not there", word(1))),
                "absent" if !Path::new(&word(1)).exists() => {}
                "absent" => return Err(format!("{} is there", word(1))),
                "holds" => {
                    let first = first_line(&word(1))?;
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
            Some("writable") => fs::File::options()
                .write(true)
                .open(word(1))
                .map(drop)
                .map_err(|e| io(&word(1), e))?,
            Some("remove-folder") => fs::remove_dir(word(1)).map_err(|e| io(&word(1), e))?,
            Some("link") => {
                let (target, at) = (word(1), word(2));
                if let Some(parent) = Path::new(&at).parent().filter(|p| !p.as_os_str().is_empty()) {
                    fs::create_dir_all(parent).map_err(|e| io(parent.to_str().unwrap_or(""), e))?;
                }
                std::os::unix::fs::symlink(&target, &at).map_err(|e| io(&at, e))?;
            }
            Some("chdir") => std::env::set_current_dir(word(1)).map_err(|e| io(&word(1), e))?,
            Some("take") => {
                let first = first_line(&word(2))?;
                self.names.insert(word(1), first);
            }
            Some("parent") => {
                let folder = Path::new(&word(2)).parent().map(|folder| folder.display().to_string());
                self.names.insert(word(1), folder.unwrap_or_default());
            }
            Some("reach") => match word(1).as_str() {
                "tcp" => {
                    use std::net::ToSocketAddrs;
                    let address = word(2)
                        .to_socket_addrs()
                        .map_err(|e| io(&word(2), e))?
                        .next()
                        .ok_or_else(|| format!("{} names no address", word(2)))?;
                    std::net::TcpStream::connect_timeout(&address, Duration::from_secs(2))
                        .map(drop)
                        .map_err(|e| io(&word(2), e))?
                }
                "unix" => std::os::unix::net::UnixStream::connect(word(2))
                    .map(drop)
                    .map_err(|e| io(&word(2), e))?,
                other => return Err(format!("reach takes tcp or unix, not {other:?}")),
            },
            Some("signal") => {
                let pid = word(1)
                    .parse()
                    .ok()
                    .and_then(rustix::process::Pid::from_raw)
                    .ok_or_else(|| format!("{:?} is not a process id", word(1)))?;
                rustix::process::kill_process(pid, rustix::process::Signal::TERM)
                    .map_err(|e| format!("process {}: {e}", word(1)))?
            }
            Some("sleep") => std::thread::sleep(seconds(&word(1))?),
            Some("await") => {
                let began = std::time::Instant::now();
                while !Path::new(&word(1)).exists() {
                    if began.elapsed() > Duration::from_secs(120) {
                        return Err(format!("{} was not there after two minutes", word(1)));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            Some("await-input") => {
                let mut left = match words.get(1) {
                    None => usize::MAX,
                    Some(count) => count.parse().map_err(|_| format!("{count:?} is not a number"))?,
                };
                let mut lines = std::io::stdin().lines();
                while left > 0
                    && let Some(line) = lines.next()
                {
                    let line = line.map_err(|error| error.to_string())?;
                    left -= usize::from(line.contains(&word(2)));
                }
            }
            Some("event") => {
                let event = provable_events::from_words(&word(1), words.get(2..).unwrap_or_default())?;
                let channel = provable_events::Channel::given().ok_or("no event channel was given")?;
                channel.send(event).map_err(|error| error.to_string())?
            }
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
}

/// The files a pattern names, by name: `FOLDER/*`, or `*END` in the working directory, each
/// as a shell would name it.
fn named(pattern: &str) -> Result<Vec<PathBuf>, String> {
    let (folder, end) = match (pattern.strip_suffix("/*"), pattern.strip_prefix('*')) {
        (Some(folder), _) => (Some(folder), ""),
        (None, Some(end)) => (None, end),
        _ => return Err(format!("each takes FOLDER/* or *END, not {pattern:?}")),
    };
    let mut names: Vec<String> = fs::read_dir(folder.unwrap_or("."))
        .map_err(|error| format!("{}: {error}", folder.unwrap_or(".")))?
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(end))
        .collect();
    names.sort();
    Ok(names
        .into_iter()
        .map(|name| match folder {
            Some(folder) => Path::new(folder).join(name),
            None => PathBuf::from(name),
        })
        .collect())
}

/// A file's first line.
fn first_line(file: &str) -> Result<String, String> {
    let held = fs::read_to_string(file).map_err(|error| format!("{file}: {error}"))?;
    Ok(held.lines().next().unwrap_or_default().to_owned())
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
    // The lines: the arguments after `--steps`, or the file beside this program.
    let (lines, arguments): (Vec<String>, Vec<String>) = if arguments.get(1).map(String::as_str) == Some("--steps") {
        (arguments[2..].to_vec(), arguments[..1].to_vec())
    } else {
        let file = match std::env::current_exe() {
            Ok(program) => {
                let mut file = program.into_os_string();
                file.push(".steps");
                file
            }
            Err(error) => {
                eprintln!("test tool: this program cannot be named: {error}");
                return ExitCode::from(2);
            }
        };
        match fs::read_to_string(&file) {
            Ok(steps) => (steps.lines().map(str::to_owned).collect(), arguments),
            Err(error) => {
                eprintln!("test tool: its steps {}: {error}", Path::new(&file).display());
                return ExitCode::from(2);
            }
        }
    };
    let mut told = Told {
        arguments,
        names: BTreeMap::new(),
    };
    for (number, line) in lines.iter().enumerate() {
        match told.line(line) {
            Ok(None) => {}
            Ok(Some(status)) => return ExitCode::from(status),
            Err(why) => {
                eprintln!("test tool: line {} ({}): {why}", number + 1, line.trim());
                return ExitCode::from(1);
            }
        }
    }
    ExitCode::SUCCESS
}
