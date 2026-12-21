//! `provable-collector`: one runs at a time, as a service of the machine; it answers askers on
//! its socket until it is stopped.

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("provable-collector: there is a collector for Linux only");
    std::process::ExitCode::from(2)
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    match linux::serve() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("provable-collector: {why}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use provable_collector::kernel::Kernel;
    use provable_collector::serve::{BACKSTOP, Options, run};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};

    const USAGE: &str = "usage: provable-collector [--socket PATH] [--buffer BYTES]";

    /// Set when the collector is asked to stop.
    static STOP: AtomicBool = AtomicBool::new(false);

    extern "C" fn stop(_signal: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }

    struct Asked {
        socket: PathBuf,
        buffer_bytes: u32,
    }

    fn asked() -> Result<Asked, String> {
        let mut asked = Asked {
            socket: PathBuf::from(provable_observe::SOCKET),
            buffer_bytes: 64 << 20,
        };
        let mut words = std::env::args_os().skip(1);
        while let Some(word) = words.next() {
            let name = word.to_string_lossy().into_owned();
            let mut value = || words.next().ok_or_else(|| format!("{name} needs a value\n{USAGE}"));
            match name.as_str() {
                "--socket" => asked.socket = PathBuf::from(value()?),
                "--buffer" => {
                    let said = value()?;
                    asked.buffer_bytes = said
                        .to_str()
                        .and_then(|said| said.parse::<u32>().ok())
                        .filter(|bytes| bytes.is_power_of_two() && *bytes >= 4096)
                        .ok_or_else(|| {
                            format!(
                                "--buffer needs a number of bytes that is a power of two, 4096 or more, and was given {}",
                                said.display()
                            )
                        })?;
                }
                _ => return Err(format!("{name} is not understood\n{USAGE}")),
            }
        }
        Ok(asked)
    }

    /// What this program is, as it says it: the store path's name, which holds a hash of all
    /// it was built from, or for one run from elsewhere the package's version.
    fn version() -> String {
        std::env::current_exe()
            .ok()
            .and_then(|program| {
                let inside = program.strip_prefix("/nix/store").ok()?;
                Some(inside.iter().next()?.to_str()?.to_owned())
            })
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
    }

    pub fn serve() -> Result<(), String> {
        let asked = asked()?;
        let mut lock = asked.socket.clone().into_os_string();
        lock.push(".lock");
        let _only = provable_collector::instance::only(&PathBuf::from(lock))?;
        for signal in [libc::SIGTERM, libc::SIGINT] {
            // SAFETY: `stop` only stores to an atomic, which a signal handler may do.
            unsafe { libc::signal(signal, stop as extern "C" fn(libc::c_int) as libc::sighandler_t) };
        }
        let kernel = Kernel::load(asked.buffer_bytes);
        match &kernel {
            Ok(_) => eprintln!(
                "provable-collector: the kernel took the programs; listening on {}",
                asked.socket.display()
            ),
            // It still answers: an asker is told why it is not watched for.
            Err(why) => eprintln!("provable-collector: it cannot watch: {why}"),
        }
        run(
            &Options {
                socket: asked.socket,
                backstop: BACKSTOP,
                version: version(),
            },
            kernel,
            &STOP,
        )
    }
}
