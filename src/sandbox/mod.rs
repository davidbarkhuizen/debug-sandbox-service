//! The sandbox: section 8 of `docs/spec.md`.
//!
//! This is a border. What is outside says what is to run ([`Order`]), and not
//! how it is shut in, so that a virtual machine could take the place of `bwrap`.

mod bwrap;
mod channel;
pub mod groups;
mod spawn;
pub mod starter;

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::process::Child;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{OFlags, fcntl_setfl};

pub use channel::{LARGEST, NoFile, Reason};
use channel::{Received, Report, receive_report};
use groups::{Group, Limits};
use spawn::Message;
pub use spawn::Spawner;

/// The program that makes the sandbox.
pub const BWRAP: &str = "/usr/bin/bwrap";

/// How much of the output and of the errors is kept, each.
pub const KEPT: usize = 1_000_000;

/// How long the output is still read when all that wrote it has been ended.
const REST: Duration = Duration::from_secs(2);

/// How long the end of a sandbox is waited for. After that, the thread that
/// starts programs goes on trying.
const END: Duration = Duration::from_secs(2);

/// What is to run in a sandbox of its own.
#[derive(Debug, Clone)]
pub struct Order {
    /// The folder that the program sees as `/work`, read only. Its path can be
    /// read inside, so it must not have the name of a user.
    pub work: PathBuf,
    /// The path of the program inside, such as `/work/seven`.
    pub program: OsString,
    /// They reach the program exactly as they are.
    pub arguments: Vec<OsString>,
    /// The program gets these and `PATH`, and nothing else.
    pub environment: Vec<(OsString, OsString)>,
    /// For all processes of the sandbox together.
    pub limits: Limits,
    /// For a program that builds.
    pub build: Option<Build>,
}

/// What a program that builds has besides.
#[derive(Debug, Clone)]
pub struct Build {
    /// The folder that it sees as `/src`, read only. For its path, the same
    /// holds as for that of `work`.
    pub source: PathBuf,
    /// The name of the file in `/out` that is wanted, by the rule of
    /// [`crate::files::is_name`]. It comes only if the program ends with 0.
    pub output: OsString,
}

/// Why there is no result.
#[derive(Debug)]
pub enum Error {
    /// The program that makes the sandbox is not there.
    Missing,
    /// A text has a zero byte in it, a path is not absolute, or a name of the
    /// environment is empty or has `=` in it.
    Invalid,
    /// The sandbox was refused. What was said about it can have paths of this
    /// machine.
    Refused(String),
    /// The thread that starts programs is gone.
    Ended,
    Failed(io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Missing => f.write_str("bwrap is not installed"),
            Error::Invalid => f.write_str("this cannot be passed to a program"),
            Error::Refused(message) => write!(f, "the sandbox does not work: {message}"),
            Error::Ended => f.write_str("the service is ending"),
            Error::Failed(error) => write!(f, "the sandbox could not be started: {error}"),
        }
    }
}

impl std::error::Error for Error {}

/// How a program came to its end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Exit(u8),
    Signal(u8),
    /// Its time was over.
    Timeout,
    NotStarted(Reason),
    /// It was ended, as a limit was reached.
    Limit(Limit),
    /// It is not known. The program has probably ended the starter.
    StarterLost,
}

/// A limit that can end a program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Memory,
}

/// What a program did. All of it is untrusted.
#[derive(Debug)]
pub struct Outcome {
    pub ended: Ended,
    /// At most [`KEPT`] bytes, from the beginning.
    pub output: Vec<u8>,
    pub errors: Vec<u8>,
    /// What was built. `None` if nothing was wanted, or if the program did not
    /// end with 0.
    pub file: Option<Result<Vec<u8>, NoFile>>,
    /// Whether some of the output or errors was left out.
    pub cut: bool,
    pub duration: Duration,
}

impl Outcome {
    /// The starter said something that is not so.
    fn lost(pipes: Pipes<'_>, duration: Duration) -> Outcome {
        Outcome {
            ended: Ended::StarterLost,
            output: pipes.output.kept,
            errors: pipes.errors.kept,
            file: None,
            cut: pipes.output.cut || pipes.errors.cut,
            duration,
        }
    }
}

/// The service's ends of a program's input, output and errors.
pub type Files = (PipeWriter, PipeReader, PipeReader);

/// A sandbox with a program in it. It ends, with all that runs in it, when
/// this is dropped.
#[derive(Debug)]
pub struct Sandbox {
    /// `None` once it is over.
    processes: Option<Processes>,
    /// To whom they are left if they do not end at once.
    spawner: Sender<Message>,
    channel: OwnedFd,
    /// What `bwrap` and the starter say. A program can write there too.
    messages: PipeReader,
    files: Option<Files>,
    wants_file: bool,
    /// Only the starter writes here.
    file: PipeReader,
}

impl Sandbox {
    /// Gives the program its input, waits for its end, and ends all else that
    /// runs inside.
    pub fn run(mut self, input: &[u8], time: Duration) -> Result<Outcome, Error> {
        let start = Instant::now();
        let files = self.take_files().ok_or(Error::Invalid)?;
        let file = self.file.try_clone().map_err(Error::Failed)?;
        let mut pipes = Pipes::new(files, file, input).map_err(Error::Failed)?;
        let mut file = None;
        let mut here = false;
        let (ended, duration) = loop {
            let Some(left) = time.checked_sub(start.elapsed()) else {
                break (Ended::Timeout, None);
            };
            if !pipes
                .wait(Some(&self.channel), left)
                .map_err(Error::Failed)?
            {
                continue;
            }
            match receive_report(&self.channel) {
                Received::Nothing => {}
                Received::Report(Report::Here) if !here => here = true,
                Received::Report(Report::Exit(code, time)) if here => {
                    break (Ended::Exit(code), Some(time));
                }
                Received::Report(Report::Signal(number, time)) if here => {
                    break (Ended::Signal(number), Some(time));
                }
                Received::Report(Report::NotStarted(reason)) if here => {
                    break (Ended::NotStarted(reason), Some(Duration::ZERO));
                }
                Received::Report(Report::File(size)) if here && file.is_none() => {
                    file = Some(Ok(size));
                }
                Received::Report(Report::NoFile(reason)) if here && file.is_none() => {
                    file = Some(Err(reason));
                }
                _ if here => break (Ended::StarterLost, None),
                _ => return Err(Error::Refused(self.message())),
            }
        };
        // No report can claim more than really went by.
        let duration = duration.unwrap_or(Duration::MAX).min(start.elapsed());

        // To be asked now: the group is gone afterwards.
        let used_up = self
            .processes
            .as_ref()
            .is_some_and(|all| all.group.memory_was_used_up());
        // The kernel ends the program, and seldom the starter.
        let ended = match ended {
            Ended::Signal(9) | Ended::StarterLost if used_up => Ended::Limit(Limit::Memory),
            other => other,
        };

        // A child can hold the output open for ever, so it does not decide.
        // If the kernel cannot end it now, the answer does not wait for that.
        let _ = self.end();
        let rest = Instant::now();
        while let Some(left) = REST.checked_sub(rest.elapsed())
            && !pipes.are_over()
        {
            pipes.wait(None, left).map_err(Error::Failed)?;
        }
        let file = match file {
            Some(Ok(size)) if pipes.file.cut || pipes.file.kept.len() != size as usize => {
                return Ok(Outcome::lost(pipes, duration));
            }
            Some(Ok(_)) => Some(Ok(std::mem::take(&mut pipes.file.kept))),
            Some(Err(reason)) => Some(Err(reason)),
            None if self.wants_file && ended == Ended::Exit(0) => {
                return Ok(Outcome::lost(pipes, duration));
            }
            None => None,
        };
        // A file counts only beside the end that it belongs to.
        let file = file.filter(|_| ended == Ended::Exit(0));
        Ok(Outcome {
            file,
            ended,
            output: pipes.output.kept,
            errors: pipes.errors.kept,
            cut: pipes.output.cut || pipes.errors.cut,
            duration,
        })
    }

    /// For who wants to read and write by itself, in place of [`Sandbox::run`].
    /// They can be taken once.
    pub fn take_files(&mut self) -> Option<Files> {
        self.files.take()
    }

    /// Ends all that runs inside, and waits until it is gone. An error says that
    /// something cannot be ended now. It is tried again when this is dropped.
    pub fn end(&mut self) -> io::Result<()> {
        let start = Instant::now();
        while let Some(processes) = &mut self.processes {
            if processes.try_end() {
                self.processes = None;
            } else if start.elapsed() > END {
                return Err(io::ErrorKind::TimedOut.into());
            } else {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(())
    }

    /// Why there is no sandbox.
    fn message(&mut self) -> String {
        // All that it said is in the pipe once it is over. An error here means
        // that there is less to say.
        let _ = self.end();
        let _ = fcntl_setfl(&self.messages, OFlags::NONBLOCK);
        let mut bytes = Vec::new();
        let _ = (&self.messages).take(1000).read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).trim_end().to_owned()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        // This does not wait. It is often done by who has others to answer.
        if let Some(mut processes) = self.processes.take()
            && !processes.try_end()
        {
            // It fails only if the service is ending, and that ends all.
            let _ = self.spawner.send(Message::Left(processes));
        }
    }
}

/// All processes of a sandbox.
#[derive(Debug)]
struct Processes {
    /// `bwrap`, or this service on the way to become it.
    child: Child,
    group: Group,
}

impl Processes {
    /// Ends all, and says whether all are gone. Does not wait.
    fn try_end(&mut self) -> bool {
        // At first, it may not be in the group yet. It fails only if it is over.
        let _ = self.child.kill();
        let empty = self.group.try_end();
        // So that the kernel forgets it.
        let over = !matches!(self.child.try_wait(), Ok(None));
        empty && over
    }
}

/// The input, output and errors of a program, none of which may hold up the
/// others: a program that never reads, or that writes without end.
struct Pipes<'a> {
    /// What is still to be written. `None` once that is over.
    input: Option<(File, &'a [u8])>,
    output: Kept,
    errors: Kept,
    file: Kept,
}

impl<'a> Pipes<'a> {
    fn new(
        (to, output, errors): Files,
        file: PipeReader,
        input: &'a [u8],
    ) -> io::Result<Pipes<'a>> {
        Ok(Pipes {
            input: Some((without_waiting(to.into())?, input)),
            output: Kept::new(without_waiting(output.into())?, KEPT),
            errors: Kept::new(without_waiting(errors.into())?, KEPT),
            file: Kept::new(without_waiting(file.into())?, LARGEST as usize),
        })
    }

    fn are_over(&self) -> bool {
        [&self.output, &self.errors, &self.file]
            .iter()
            .all(|kept| kept.from.is_none())
    }

    /// Waits until something can be done, and does it. Says whether there is
    /// something on the channel.
    fn wait(&mut self, channel: Option<&OwnedFd>, time: Duration) -> io::Result<bool> {
        let mut files = Vec::with_capacity(5);
        if let Some(channel) = channel {
            files.push(PollFd::new(channel, PollFlags::IN));
        }
        for kept in [&self.output, &self.errors, &self.file] {
            if let Some(from) = &kept.from {
                files.push(PollFd::new(from, PollFlags::IN));
            }
        }
        if let Some((to, _)) = &self.input {
            files.push(PollFd::new(to, PollFlags::OUT));
        }
        let time = Timespec::try_from(time).map_err(|_| io::ErrorKind::InvalidInput)?;
        match poll(&mut files, Some(&time)) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
        let reported = channel.is_some() && !files[0].revents().is_empty();
        drop(files);

        // None of these waits, so it does no harm to try all.
        self.output.read();
        self.errors.read();
        self.file.read();
        self.write();
        Ok(reported)
    }

    fn write(&mut self) {
        let Some((to, rest)) = &mut self.input else {
            return;
        };
        match to.write(rest) {
            Ok(size) if size < rest.len() => *rest = &rest[size..],
            Err(error) if waits(&error) => {}
            // All is written, or the program does not want it. Closing it tells
            // the program that there is no more.
            _ => self.input = None,
        }
    }
}

/// What a program wrote, up to a limit. The rest is read too, so that the
/// program does not stand still.
struct Kept {
    /// `None` once it is over.
    from: Option<File>,
    kept: Vec<u8>,
    most: usize,
    cut: bool,
}

impl Kept {
    fn new(from: File, most: usize) -> Kept {
        Kept {
            from: Some(from),
            kept: Vec::new(),
            most,
            cut: false,
        }
    }

    fn read(&mut self) {
        let Some(from) = &mut self.from else {
            return;
        };
        let mut bytes = [0; 65536];
        match from.read(&mut bytes) {
            Ok(0) => self.from = None,
            Ok(size) => {
                let room = (self.most - self.kept.len()).min(size);
                self.kept.extend_from_slice(&bytes[..room]);
                self.cut |= room < size;
            }
            Err(error) if waits(&error) => {}
            Err(_) => self.from = None,
        }
    }
}

/// Reading and writing then never waits.
fn without_waiting(file: OwnedFd) -> io::Result<File> {
    fcntl_setfl(&file, OFlags::NONBLOCK)?;
    Ok(File::from(file))
}

fn waits(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}
