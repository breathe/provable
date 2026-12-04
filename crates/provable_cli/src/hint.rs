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

/// Take every hint that is waiting on `listener` and close it: how many there were. For a
/// machine whose service manager owns the socket and starts the follower when a hint
/// comes: nothing of provable's then stays running to listen. The follower takes what is
/// waiting as it starts, so its run answers them all; a hint that comes while it runs
/// waits, and the service manager starts it once more for however many did.
pub fn drain(listener: &TcpListener) -> usize {
    if listener.set_nonblocking(true).is_err() {
        return 0;
    }
    // Whatever was sent is not read: a connection is the whole hint. The first error ends
    // it: nothing more is waiting, or this is no listening socket at all.
    std::iter::from_fn(|| listener.accept().ok()).count()
}

/// [`drain`] the listening socket this process was started with as its standard input, as
/// a service manager hands one over (launchd's `inetdCompatibility`, or a systemd socket
/// given as input). A standard input that is no such socket has no hints waiting.
pub fn drain_standard_input() -> usize {
    use std::os::fd::AsFd as _;
    match std::io::stdin().as_fd().try_clone_to_owned() {
        Ok(socket) => drain(&TcpListener::from(socket)),
        Err(_) => 0,
    }
}
