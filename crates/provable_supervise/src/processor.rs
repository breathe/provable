//! Which processor this machine has: what a command costs is compared only with what it cost
//! on one like it.

/// The processor's name as its maker gives it, and how many of them a command here may use,
/// for example `Name 5, 16 processors`. None when the system does not say.
pub fn processor() -> Option<String> {
    let name = name()?;
    let count = std::thread::available_parallelism().ok()?;
    match name.trim() {
        "" => None,
        name => Some(format!("{name}, {count} processors")),
    }
}

#[cfg(target_os = "macos")]
fn name() -> Option<String> {
    crate::follow::processor_name()
}

#[cfg(not(target_os = "macos"))]
fn name() -> Option<String> {
    let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    let line = text.lines().find(|line| line.starts_with("model name"))?;
    Some(line.split_once(':')?.1.to_owned())
}
