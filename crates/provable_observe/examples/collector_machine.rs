//! What the test of the collector in a machine of its own (`nix/collector/machine.py`) runs
//! there. It is no part of the collector's package.
//!
//! ```text
//! collector_machine ask observe|observe+usage PROCESS OUT
//! collector_machine serve ADDRESS ...
//! collector_machine move ADDRESS ...
//! ```
//!
//! `ask` asks the machine's collector to follow a process, by what a run asks with: its
//! standard input is the lease, and the answer goes to OUT as it comes. Once all of it is
//! there OUT.whole is made: whoever reads the lines waits for that.
//!
//! `serve` answers on each address until it is stopped. `move` moves a known number of bytes
//! to and from each such address, and more over the machine's own loopback, and says what it
//! received from the others and sent them: what is counted is held to that.

use provable_observe::ask::{self, Asked, OBSERVE, OBSERVE_WITH_USAGE};
use std::error::Error;
use std::io::{Read, Write};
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
        _ => Err("it is told to ask, serve or move".into()),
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
        out: PathBuf::from(out),
        under: vec![],
        socket: PathBuf::from(provable_observe::SOCKET),
        usage,
    };
    ask::run(&asked, std::io::stdin())?;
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
