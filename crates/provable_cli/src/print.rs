//! What a command says, printed. A reader that has read enough (`| head`) closes the pipe,
//! and the standard library's `println!` then ends the program where it stands, which may be
//! between a commit's being published and the rest. So these stand in its place, by the same
//! names: what cannot be written is not said, and the command goes on.

use std::fmt::Arguments;
use std::io::Write;

/// Write `text` to `out`, as far as it takes it.
pub fn to(mut out: impl Write, text: Arguments) {
    let _ = out.write_fmt(text);
}

#[macro_export]
macro_rules! print {
    ($($said:tt)*) => { $crate::print::to(std::io::stdout().lock(), format_args!($($said)*)) };
}

#[macro_export]
macro_rules! println {
    () => { $crate::print!("\n") };
    ($($said:tt)*) => { $crate::print::to(std::io::stdout().lock(), format_args!("{}\n", format_args!($($said)*))) };
}

#[macro_export]
macro_rules! eprintln {
    () => { $crate::print::to(std::io::stderr().lock(), format_args!("\n")) };
    ($($said:tt)*) => { $crate::print::to(std::io::stderr().lock(), format_args!("{}\n", format_args!($($said)*))) };
}
