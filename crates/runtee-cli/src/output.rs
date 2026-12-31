//! Writing to the terminal or a pipe that may be gone.

#![forbid(unsafe_code)]

use std::io::{self, Write};

/// Prints to stdout. A reader that has left, as in `runtee ... | head -1`, changes nothing about
/// the result.
pub(crate) fn print(text: &str) {
    let mut stdout = io::stdout().lock();
    let _ = stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush());
}

/// Prints one line to stderr, marked as coming from runtee and not from the command.
pub(crate) fn warn(message: &str) {
    let _ = writeln!(io::stderr().lock(), "runtee: {}", message.trim_end());
}
