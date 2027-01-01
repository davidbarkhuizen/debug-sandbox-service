//! The sandbox: section 8 of `docs/spec.md`.
//!
//! This is a border. What is outside says what is to run ([`Order`]), and not
//! how it is shut in, so that a virtual machine could take the place of `bwrap`.

mod bwrap;
mod spawn;

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;
use std::process::{Child, ChildStderr, ChildStdout, ExitStatus};

pub use spawn::Spawner;

/// The program that makes the sandbox.
pub const BWRAP: &str = "/usr/bin/bwrap";

/// What is to run in a sandbox of its own.
#[derive(Debug, Clone)]
pub struct Order {
    /// The folder that the program sees as `/work`, read only. Its path can be
    /// read inside, so it must not have the name of a user.
    pub work: PathBuf,
    /// The path of the program inside, such as `/work/seven`.
    pub program: OsString,
    pub arguments: Vec<OsString>,
}

/// Why nothing was started.
#[derive(Debug)]
pub enum Error {
    /// The program that makes the sandbox is not there.
    Missing,
    /// A text has a zero byte in it, or a path is not absolute.
    Invalid,
    /// The thread that starts programs is gone.
    Ended,
    Failed(io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Missing => f.write_str("bwrap is not installed"),
            Error::Invalid => f.write_str("this cannot be passed to a program"),
            Error::Ended => f.write_str("the service is ending"),
            Error::Failed(error) => write!(f, "the sandbox could not be started: {error}"),
        }
    }
}

impl std::error::Error for Error {}

/// A sandbox with a program in it. It ends, with all that runs in it, when
/// this is dropped.
#[derive(Debug)]
pub struct Sandbox {
    child: Child,
}

impl Sandbox {
    /// What the program writes. Can be taken once. It is untrusted, and can be
    /// without end.
    pub fn take_output(&mut self) -> Option<(ChildStdout, ChildStderr)> {
        Some((self.child.stdout.take()?, self.child.stderr.take()?))
    }

    /// How `bwrap` ended, if it has. It gives the exit code of the program, and
    /// 128 and the number for a signal. So this does not say for sure how the
    /// program ended.
    pub fn ended(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    /// Ends all that runs inside.
    pub fn end(&mut self) -> io::Result<ExitStatus> {
        // The kernel then ends the first process inside, as it follows its
        // parent, and with that one all others.
        self.child.kill()?;
        self.child.wait()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // It fails only if the sandbox is over already.
        let _ = self.end();
    }
}
