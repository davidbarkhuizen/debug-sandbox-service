//! What runs in the sandbox beside the program: this same binary, by the hidden
//! command `starter`. It starts the program, and reports how that really ended.
//!
//! From outside, a crash by signal 11 and `exit(139)` look the same, and a
//! program that is not there looks like one that ended with 1.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::FileExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

use rustix::fs::{FileType, Mode, OFlags, fstat, open};
use rustix::io::Errno;
use rustix::process::{
    DumpableBehavior, Pid, Resource, Rlimit, Signal, kill_process_group, set_dumpable_behavior,
    setrlimit,
};

use super::channel::{LARGEST, NoFile, Reason, Report, receive_task, send_report};
use super::groups;

/// Goes into a control group, sets the limit for core files, and then becomes
/// another program, which is `bwrap`. The hidden command `enter` has the path of the group, the program
/// and its arguments.
pub fn enter(arguments: &[OsString]) -> ExitCode {
    let [group, program, arguments @ ..] = arguments else {
        return ExitCode::FAILURE;
    };
    // With exactly 1, the kernel starts no handler for crashes, which would run
    // outside the sandbox. With 0, it would. Inside, nobody can change it any
    // more: see `filter`.
    let least = Rlimit {
        current: Some(1),
        maximum: Some(1),
    };
    let ready = setrlimit(Resource::Core, least)
        .map_err(io::Error::from)
        .and_then(|()| groups::enter(Path::new(group)));
    let error = match ready {
        // It comes back only if it fails.
        Ok(()) => Command::new(program).args(arguments).exec(),
        Err(error) => error,
    };
    eprintln!("enter: {error}");
    ExitCode::FAILURE
}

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
    // It ends all processes that it can reach. So it does nothing if it is not
    // in a sandbox, where it always has this number, below `bwrap`.
    if std::process::id() != 2 || std::os::unix::process::parent_id() != 1 {
        return Err(io::Error::other("this runs only in a sandbox"));
    }
    let channel = io::stdin();
    // Its own files in `/proc` are closed to it, as its binary cannot be read.
    // They are open only for this. No program is here yet.
    set_dumpable_behavior(DumpableBehavior::Dumpable)?;
    let order_of_end = File::options()
        .read(true)
        .write(true)
        .open("/proc/self/oom_score_adj");
    // The program has the same account. This closes the open files and the
    // memory of the starter to it.
    set_dumpable_behavior(DumpableBehavior::NotDumpable)?;
    let order_of_end = order_of_end?;
    let usual = io::read_to_string(&order_of_end)?;
    // A program that goes on writing gets `SIGXFSZ`, or an error if it ignores
    // that. It cannot raise the limit again.
    let most = Some(LARGEST.into());
    setrlimit(
        Resource::Fsize,
        Rlimit {
            current: most,
            maximum: most,
        },
    )?;
    send_report(&channel, Report::Here)?;

    let (task, [input, output, errors, file]) = receive_task(&channel)?;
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
    // If memory runs out, the program and its children go first, and not the
    // starter. They get this from it, so it holds for them from the beginning.
    order_of_end.write_all_at(b"1000", 0)?;
    let start = Instant::now();
    let mut started = command.spawn();
    // The service wrote the file a moment ago. Another program that it started
    // just then has it open for writing until that one really runs.
    while let Err(error) = &started
        && Errno::from_io_error(error) == Some(Errno::TXTBSY)
        && start.elapsed() < Duration::from_secs(1)
    {
        std::thread::sleep(Duration::from_millis(5));
        started = command.spawn();
    }
    order_of_end.write_all_at(usual.as_bytes(), 0)?;
    // The starter would otherwise hold the output open.
    drop(command);
    let report = match started {
        Err(error) => Report::NotStarted(reason(&error)),
        Ok(mut child) => {
            let status = child.wait()?;
            let time = start.elapsed();
            match (status.code(), status.signal()) {
                // Both always fit: the kernel keeps 8 and 7 bits of them.
                (Some(code), _) => {
                    if let (0, Some(name)) = (code, &task.output) {
                        end_all_others()?;
                        send_report(&channel, send_file(name, File::from(file))?)?;
                    }
                    Report::Exit(code as u8, time)
                }
                (None, Some(signal)) => Report::Signal(signal as u8, time),
                (None, None) => return Err(io::ErrorKind::InvalidData.into()),
            }
        }
    };
    send_report(&channel, report)
}

/// Nothing may change the output while it is read. What a builder left behind
/// could do so.
fn end_all_others() -> io::Result<()> {
    loop {
        // This means all but the sender and the first process, which is `bwrap`.
        match kill_process_group(Pid::INIT, Signal::KILL) {
            // None is left, also none that is ending.
            Err(Errno::SRCH) => return Ok(()),
            Err(error) => return Err(error.into()),
            // The time of the order ends this, if it takes too long.
            Ok(()) => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

/// Writes the file of `/out` into the pipe, if it is one.
fn send_file(name: &OsStr, mut pipe: File) -> io::Result<Report> {
    // Not through a link, and not waiting for the other end of a pipe.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = match open(Path::new("/out").join(name), flags, Mode::empty()) {
        Ok(file) => file,
        Err(Errno::NOENT) => return Ok(Report::NoFile(NoFile::Missing)),
        // A link, and a socket.
        Err(Errno::LOOP | Errno::NXIO) => return Ok(Report::NoFile(NoFile::NotAFile)),
        Err(_) => return Ok(Report::NoFile(NoFile::Unreadable)),
    };
    let about = fstat(&file)?;
    if !FileType::from_raw_mode(about.st_mode).is_file() {
        return Ok(Report::NoFile(NoFile::NotAFile));
    }
    match u32::try_from(about.st_size) {
        Ok(size) if size <= LARGEST => {
            io::copy(&mut File::from(file).take(size.into()), &mut pipe)?;
            Ok(Report::File(size))
        }
        _ => Ok(Report::NoFile(NoFile::TooLarge)),
    }
}

fn reason(error: &io::Error) -> Reason {
    match Errno::from_io_error(error) {
        Some(Errno::NOENT | Errno::NOTDIR) => Reason::NotFound,
        Some(Errno::ACCESS | Errno::PERM | Errno::ISDIR) => Reason::NotExecutable,
        Some(Errno::NOEXEC | Errno::LIBBAD) => Reason::WrongFormat,
        _ => Reason::Other,
    }
}
