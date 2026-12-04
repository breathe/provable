//! Being told to look.
//!
//! A machine that follows a channel, or builds what a gate asks for, finds out by asking: a
//! ref, every interval. That is what its correctness stands on, since a machine that was
//! asleep or cut off catches up the next time it asks. But whoever just moved the ref knows
//! it moved, and can say so: a hint. A hint is a connection to a port the other machine
//! listens on, and nothing more. It carries no data and no authority; the machine it
//! reaches does what it does on its interval, sooner: it reads the ref and acts only on
//! what a key it names signed. So a hint needs no credential, one that is lost costs an
//! interval, and one that anybody sends costs one look.

use std::io::Write;
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// How long a hint may take to reach a machine before it is given up on: the machine will
/// look by itself soon enough.
const REACH: Duration = Duration::from_secs(2);

/// Tell the machine listening at each of `addresses` (`host:port`) to look. What became of
/// each, in order: a hint that cannot be delivered is said and is no failure of the caller's.
pub fn send(addresses: &[String]) -> Vec<(String, Result<(), String>)> {
    addresses
        .iter()
        .map(|address| {
            let told = address
                .to_socket_addrs()
                .map_err(|e| e.to_string())
                .and_then(|mut found| found.next().ok_or("it names no address".to_owned()))
                .and_then(|to| TcpStream::connect_timeout(&to, REACH).map_err(|e| e.to_string()))
                .and_then(|mut stream| stream.write_all(b"provable: look\n").map_err(|e| e.to_string()));
            (address.clone(), told)
        })
        .collect()
}

/// Listen on `listener`, and call `look` once for each hint, or once for several that came
/// while it was looking: a burst of hints is one more look, never one each. It does not
/// return while the listener stands.
pub fn listen(listener: TcpListener, mut look: impl FnMut()) {
    let pending = Arc::new((Mutex::new(false), Condvar::new()));
    let told = Arc::clone(&pending);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            // Whatever was sent is not read: a connection is the whole hint.
            drop(stream);
            let (wanted, woken) = &*told;
            *wanted.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
            woken.notify_one();
        }
    });
    let (wanted, woken) = &*pending;
    loop {
        let mut hinted = wanted.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        while !*hinted {
            hinted = woken.wait(hinted).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        *hinted = false;
        drop(hinted);
        look();
    }
}
