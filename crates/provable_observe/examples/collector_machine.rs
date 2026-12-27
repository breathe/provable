//! What the test of the collector in a machine of its own (`nix/collector/machine.py`) runs
//! there. It is no part of the collector's package.
//!
//! ```text
//! collector_machine ask observe|observe+usage PROCESS OUT
//! collector_machine serve ADDRESS ...
//! collector_machine move ADDRESS ...
//! collector_machine crowd PROCESSES EACH
//! collector_machine told OUT FOLDER PROCESSES EACH
//! ```
//!
//! `ask` asks the machine's collector to follow a process, by what a run asks with: its
//! standard input is the lease, and the answer goes to OUT as it comes. Once all of it is
//! there OUT.whole is made: whoever reads the lines waits for that.
//!
//! `serve` answers on each address until it is stopped. `move` moves a known number of bytes
//! to and from each such address, and more over the machine's own loopback, and says what it
//! received from the others and sent them: what is counted is held to that.
//!
//! `crowd` runs that many processes at once. Each does the same things EACH times in the
//! folder it is in, under names that hold its own process id: it opens and asks about a file
//! that is not there, and one that is, and now and then runs a program. It sleeps for a
//! moment between some, so that they take the processors from each other in the middle of
//! things. `told` holds what an answer says to what such a crowd did, name by name, and says
//! what is not as it was.

use provable_observe::ask::{self, Asked, OBSERVE, OBSERVE_WITH_USAGE};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::error::Error;
use std::io::{BufRead, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::process::ExitCode;

type Done = Result<(), Box<dyn Error>>;

const STREAM: u16 = 7001;
const DATAGRAM: u16 = 7002;
/// What one use of an address gives and takes over a stream, and in a message.
const GIVEN: usize = 1_000_000;
const TAKEN: usize = 3_000_000;
const ASKED: [u8; 300] = [b'a'; 300];
const ANSWERED: [u8; 400] = [b'b'; 400];

fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let done = match words.as_slice() {
        ["ask", what, process, out] => ask(what, process, out),
        ["serve", addresses @ ..] => serve(addresses),
        ["move", addresses @ ..] => move_bytes(addresses),
        ["crowd", processes, each] => crowd(processes, each),
        ["one", each] => one(each),
        ["nothing"] => Ok(()),
        ["told", out, folder, processes, each] => told(out, folder, processes, each),
        _ => Err("it is told to ask, serve, move, crowd or told".into()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("collector_machine: {why}");
            ExitCode::FAILURE
        }
    }
}

fn ask(what: &str, process: &str, out: &str) -> Done {
    let usage = match what {
        OBSERVE => false,
        OBSERVE_WITH_USAGE => true,
        _ => return Err(format!("{what} is nothing a collector is asked").into()),
    };
    let asked = Asked {
        root: process.parse()?,
        under: vec![],
        socket: PathBuf::from(provable_observe::SOCKET),
        usage,
    };
    let mut said = std::fs::File::options().create(true).append(true).open(out)?;
    ask::run(&asked, std::io::stdin(), &mut said)?;
    std::fs::File::create(format!("{out}.whole"))?;
    Ok(())
}

fn addresses(words: &[&str]) -> Result<Vec<IpAddr>, Box<dyn Error>> {
    Ok(words.iter().map(|word| word.parse()).collect::<Result<_, _>>()?)
}

/// Read `size` bytes, looked at first and then read: they are received once.
fn read(stream: &mut TcpStream, size: usize) -> Done {
    stream.peek(&mut [0; 1000])?;
    stream.read_exact(&mut vec![0; size])?;
    Ok(())
}

/// Answer on `address` from now on. It listens when this returns.
fn answer(address: IpAddr) -> Done {
    let streams = TcpListener::bind((address, STREAM))?;
    let messages = UdpSocket::bind((address, DATAGRAM))?;
    std::thread::spawn(move || {
        for stream in streams.incoming() {
            let mut stream = stream.expect("a stream is accepted");
            read(&mut stream, GIVEN).expect("what is given is read");
            stream.write_all(&vec![b't'; TAKEN]).expect("what is taken is sent");
        }
    });
    std::thread::spawn(move || {
        loop {
            let (_, asker) = messages.recv_from(&mut [0; 1000]).expect("a message is received");
            messages.send_to(&ANSWERED, asker).expect("a message is answered");
        }
    });
    Ok(())
}

fn serve(words: &[&str]) -> Done {
    for address in addresses(words)? {
        answer(address)?;
    }
    println!("serving");
    loop {
        std::thread::park();
    }
}

/// How many times a process of a crowd does its things for each program it runs.
const PER_RUN: u32 = 40;

fn myself(words: &[&str]) -> std::io::Result<std::process::Child> {
    std::process::Command::new(std::env::current_exe()?).args(words).spawn()
}

fn ends_well(mut process: std::process::Child) -> Done {
    match process.wait()?.success() {
        true => Ok(()),
        false => Err("a process of the crowd failed".into()),
    }
}

fn crowd(processes: &str, each: &str) -> Done {
    let running = (0..processes.parse()?)
        .map(|_| myself(&["one", each]))
        .collect::<Result<Vec<_>, _>>()?;
    running.into_iter().try_for_each(ends_well)
}

/// One process of a crowd.
fn one(each: &str) -> Done {
    let process = std::process::id();
    let there = process.to_string();
    std::fs::File::create(&there)?;
    for number in 0..each.parse::<u32>()? {
        let name = format!("{process}-{number}");
        if std::fs::File::open(&name).is_ok() || std::fs::metadata(&name).is_ok() {
            return Err(format!("{name} is there").into());
        }
        std::fs::File::open(&there)?;
        std::fs::metadata(&there)?;
        if number % PER_RUN == 0 {
            ends_well(myself(&["nothing"])?)?;
        }
        // As many steps apart as differ from process to process, so they do not keep time.
        if number % (7 + process % 11) == 0 {
            std::thread::sleep(std::time::Duration::from_micros(30));
        }
    }
    Ok(())
}

/// Hold the lines in `out` to what a crowd in `folder` did.
fn told(out: &str, folder: &str, processes: &str, each: &str) -> Done {
    let (processes, each): (u64, u64) = (processes.parse()?, each.parse()?);
    // Each thing done, with how often it was done, and how often it is there.
    let mut names: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut there: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let (mut wrong, mut unseen, mut lost, mut events) = (0, 0, Value::Null, Value::Null);
    let mut examples = vec![];
    let runs = std::env::current_exe()?;
    for line in std::io::BufReader::new(std::fs::File::open(out)?).lines() {
        let line: Value = serde_json::from_str(&line?)?;
        let kind = line["kind"].as_str().unwrap_or_default().to_owned();
        let path = line["path"].as_str().unwrap_or_default();
        match kind.as_str() {
            "observed" => (lost, events) = (line["lost"].clone(), line["events"].clone()),
            "exec" if std::path::Path::new(path) == runs => *kinds.entry(kind).or_default() += 1,
            "fork" | "exit" => *kinds.entry(kind).or_default() += 1,
            "open" | "look" => {
                let Some((_, name)) = path.rsplit_once('/').or(Some(("", path))) else {
                    continue;
                };
                let (process, number) = match name.split_once('-') {
                    Some((process, number)) => (process, number),
                    None => (name, ""),
                };
                let number_ok = number.is_empty() || number.parse::<u64>().is_ok();
                if process.parse::<u64>().is_err() || !number_ok || line["mode"] == "w" {
                    continue;
                }
                let came = (
                    line["ok"].as_bool().unwrap_or(true),
                    line["as_asked"].as_bool().unwrap_or(false),
                );
                unseen += u64::from(came == (true, true));
                let as_it_was = path == format!("{folder}/{name}")
                    && line["pid"].as_u64() == process.parse().ok()
                    && (came == (true, true) || came.0 == number.is_empty());
                if !as_it_was {
                    wrong += 1;
                    examples.extend((examples.len() < 5).then_some(line.clone()));
                }
                let seen = if number.is_empty() { &mut there } else { &mut names };
                *seen.entry((kind, name.to_owned())).or_default() += 1;
            }
            _ => {}
        }
    }
    // Each name that is not there was asked for once, and the one that is EACH times.
    let twice: u64 = names.values().map(|times| times - 1).sum::<u64>()
        + there.values().map(|times| times.saturating_sub(each)).sum::<u64>();
    let missing =
        4 * processes * each - (names.len() as u64 + there.values().map(|times| each.min(*times)).sum::<u64>());
    // Every process of the crowd, and every program each of them ran.
    let programs = processes * (1 + each.div_ceil(u64::from(PER_RUN)));
    println!(
        "{}",
        json!({"missing": missing, "twice": twice, "wrong": wrong, "unseen": unseen, "lost": lost, "events": events,
            "programs": programs, "kinds": kinds, "examples": examples})
    );
    Ok(())
}

fn move_with(address: IpAddr) -> Done {
    let mut stream = TcpStream::connect((address, STREAM))?;
    stream.write_all(&vec![b'g'; GIVEN])?;
    read(&mut stream, TAKEN)?;
    // Not connected: each message says where it goes, and where it came from.
    let any: IpAddr = match address {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let messages = UdpSocket::bind((any, 0))?;
    messages.send_to(&ASKED, (address, DATAGRAM))?;
    messages.recv_from(&mut [0; 1000])?;
    Ok(())
}

fn move_bytes(words: &[&str]) -> Done {
    let others = addresses(words)?;
    for own in [IpAddr::from(Ipv4Addr::LOCALHOST), Ipv6Addr::LOCALHOST.into()] {
        answer(own)?;
        move_with(own)?;
    }
    for other in &others {
        move_with(*other)?;
    }
    let each = others.len();
    println!(
        "[{}, {}]",
        each * (TAKEN + ANSWERED.len()),
        each * (GIVEN + ASKED.len())
    );
    Ok(())
}
