//! For clients on another machine, which come by SSH: `access` runs there, and
//! `connect` here, with what it needs.

pub mod access;
mod certificate;
pub mod connect;
mod shown;
mod ssh;

/// The longest line that `access` writes, with its end.
const LONGEST: usize = 10_000;
