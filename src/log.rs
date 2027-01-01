//! The log, which is the standard error. systemd puts it into the journal.
//!
//! It has no secrets, arguments, files or results, and no word that a client
//! chose: only names and codes that the service knows itself.

use std::fmt::Display;
use std::io::{self, Write};

pub fn log(line: impl Display) {
    // Not `eprintln`, which panics if nobody takes it.
    let _ = writeln!(io::stderr(), "{line}");
}

/// What a panic says can have a part of a source in it. So from now on, only its
/// place is logged.
pub fn only_places_of_panics() {
    std::panic::set_hook(Box::new(|panic| match panic.location() {
        Some(place) => log(format_args!("panic at {}:{}", place.file(), place.line())),
        None => log("panic"),
    }));
}
