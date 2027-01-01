//! What runs in the sandbox beside the program: this same binary, by the hidden
//! command `starter`. It starts the program, and reports how that really ended.
//!
//! From outside, a crash by signal 11 and `exit(139)` look the same, and a
//! program that is not there looks like one that ended with 1.

use std::io;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, ExitCode};
use std::time::Instant;

use rustix::io::Errno;
use rustix::process::{DumpableBehavior, Resource, Rlimit, set_dumpable_behavior, setrlimit};

use super::channel::{Reason, Report, receive_task, send_report};

/// Its channel is its standard input.
pub fn main() -> ExitCode {
    match serve() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("starter: {error}");
            ExitCode::FAILURE
        }
    }
}

fn serve() -> io::Result<()> {
    let channel = io::stdin();
    // The program has the same account. This closes the open files and the
    // memory of the starter to it.
    set_dumpable_behavior(DumpableBehavior::NotDumpable)?;
    // With exactly 1, the kernel starts no handler for crashes, which would run
    // outside the sandbox. With 0, it would.
    let least = Some(1);
    setrlimit(
        Resource::Core,
        Rlimit {
            current: least,
            maximum: least,
        },
    )?;
    send_report(&channel, Report::Here)?;

    let (task, [input, output, errors]) = receive_task(&channel)?;
    let mut command = Command::new(&task.program);
    command
        .args(&task.arguments)
        .env_clear()
        .envs(task.environment)
        .stdin(input)
        .stdout(output)
        .stderr(errors)
        // So that a signal to its own group does not end the starter.
        .process_group(0);
    let start = Instant::now();
    let started = command.spawn();
    // The starter would otherwise hold the output open.
    drop(command);
    let report = match started {
        Err(error) => Report::NotStarted(reason(&error)),
        Ok(mut child) => {
            let status = child.wait()?;
            let time = start.elapsed();
            match (status.code(), status.signal()) {
                // Both always fit: the kernel keeps 8 and 7 bits of them.
                (Some(code), _) => Report::Exit(code as u8, time),
                (None, Some(signal)) => Report::Signal(signal as u8, time),
                (None, None) => return Err(io::ErrorKind::InvalidData.into()),
            }
        }
    };
    send_report(&channel, report)
}

fn reason(error: &io::Error) -> Reason {
    match Errno::from_io_error(error) {
        Some(Errno::NOENT | Errno::NOTDIR) => Reason::NotFound,
        Some(Errno::ACCESS | Errno::PERM | Errno::ISDIR) => Reason::NotExecutable,
        Some(Errno::NOEXEC | Errno::LIBBAD) => Reason::WrongFormat,
        _ => Reason::Other,
    }
}
