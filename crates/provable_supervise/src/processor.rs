//! Which processor this machine has, and which version of its system: what a command costs
//! is compared only with what it cost on one like it, and what it asks of the kernel is
//! answered by that version.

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

/// The version of the system this machine runs now: `macOS 27.3 (26C62)`, with its build,
/// or `Linux 6.18.2`, the kernel's. It is the one that was started, not one installed
/// since. None when the system does not say.
pub fn system_version() -> Option<String> {
    version()
}

#[cfg(target_os = "macos")]
fn name() -> Option<String> {
    crate::follow::said(c"machdep.cpu.brand_string")
}

#[cfg(target_os = "macos")]
fn version() -> Option<String> {
    let of = |name| crate::follow::said(name).filter(|said| !said.is_empty());
    Some(format!(
        "macOS {} ({})",
        of(c"kern.osproductversion")?,
        of(c"kern.osversion")?
    ))
}

#[cfg(not(target_os = "macos"))]
fn version() -> Option<String> {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok()?;
    Some(release.trim())
        .filter(|release| !release.is_empty())
        .map(|release| format!("Linux {release}"))
}

#[cfg(not(target_os = "macos"))]
fn name() -> Option<String> {
    let text = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    let line = text.lines().find(|line| line.starts_with("model name"))?;
    Some(line.split_once(':')?.1.to_owned())
}

#[cfg(test)]
mod tests {
    /// The system says its version here, as passes hold it: its name, then a number.
    #[test]
    fn the_systems_version_is_its_name_and_a_number() {
        let said = super::system_version().unwrap();
        let number = said.strip_prefix("macOS ").or_else(|| said.strip_prefix("Linux "));
        assert!(
            number.unwrap().starts_with(|first: char| first.is_ascii_digit()),
            "{said}"
        );
    }
}
