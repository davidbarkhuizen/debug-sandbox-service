//! The sandbox: section 8 of `docs/spec.md`.
//!
//! This is a border. What is outside says what is to run ([`Order`]), and not
//! how it is shut in, so that a virtual machine could take the place of `bwrap`.

mod bwrap;
mod channel;
mod filter;
pub mod groups;
mod left;
mod spawn;
pub mod starter;

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;
use std::process::Child;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{OFlags, fcntl_setfl};

use crate::stop::Stop;

pub use channel::{LARGEST, NoFile, Reason};
use channel::{Received, Report, receive_report, send_abort};
use groups::{Group, Limits};
pub use left::{LISTED, Left};
use spawn::Message;
pub use spawn::Spawner;

/// The program that makes the sandbox.
pub const BWRAP: &str = "/usr/bin/bwrap";

/// How much a program can write as output and errors, together. Then it is ended.
pub const KEPT: usize = 1_000_000;

/// How much of a program of [`Kind::Telling`] is kept of what it tells.
pub const TOLD: usize = 4_000_000;

/// How long the output is still read when all that wrote it has been ended.
const REST: Duration = Duration::from_secs(2);

/// How long the end of a sandbox is waited for. After that, the thread that
/// starts programs goes on trying.
const END: Duration = Duration::from_secs(2);

/// How long a program that [`Kind::is_tree`] has after `SIGABRT`.
const ASKED: Duration = Duration::from_secs(1);

/// What is to run in a sandbox of its own.
#[derive(Debug, Clone)]
pub struct Order {
    /// The folder that the program sees as `/work`. Nothing inside can change it.
    /// Its path can be read inside, so it must not have the name of a user.
    pub work: PathBuf,
    /// The path of the program inside, such as `/work/seven`.
    pub program: OsString,
    /// They reach the program exactly as they are.
    pub arguments: Vec<OsString>,
    /// The program gets these and `PATH`, and nothing else.
    pub environment: Vec<(OsString, OsString)>,
    /// For all processes of the sandbox together.
    pub limits: Limits,
    pub kind: Kind,
}

/// What is different for some programs.
#[derive(Debug, Clone)]
pub enum Kind {
    /// It starts in `/tmp`, and `/work` is read only.
    Program,
    /// As [`Kind::Program`], and it builds a file.
    Build(Build),
    /// `/work` is a tree of files. The program starts there and can write there,
    /// in memory: what it wrote is gone afterwards, but for a list of it. If its
    /// time is over, it gets `SIGABRT`, and [`ASKED`] to say where it is.
    Tree,
    /// As [`Kind::Tree`], but its standard input is a pipe to the service, into
    /// which it writes: [`Outcome::told`]. It has no other input.
    Telling,
}

impl Kind {
    fn is_tree(&self) -> bool {
        matches!(self, Kind::Tree | Kind::Telling)
    }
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
    /// By [`Stop`]. All that ran is gone, or is being ended.
    Stopped,
    Failed(io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Missing => f.write_str("bwrap is not installed"),
            Error::Invalid => f.write_str("this cannot be passed to a program"),
            Error::Refused(message) => write!(f, "the sandbox does not work: {message}"),
            Error::Ended => f.write_str("the service is ending"),
            Error::Stopped => f.write_str("it was stopped"),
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

impl Ended {
    /// What the client should be told besides, if the end does not explain
    /// itself.
    pub fn explanation(self) -> Option<&'static str> {
        (self == Ended::Signal(filter::SIGSYS))
            .then_some("int 0x80 is not allowed here: use syscall")
    }
}

/// The signal for a file that is larger than [`LARGEST`]. A program can send it
/// to itself, and then the limit is named as well.
const SIGXFSZ: u8 = 25;

/// A limit, but that for the time: see [`Ended::Timeout`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Limit {
    Memory,
    /// Ends no program: it cannot start more, and goes on.
    Processes,
    Output,
    FileSize,
}

/// What a program did. All of it is untrusted.
#[derive(Debug)]
pub struct Outcome {
    pub ended: Ended,
    /// The limits that were reached, and did not end the program. A file that is
    /// too large is not seen if the program ignores the signal, or if a child
    /// wrote it.
    pub reached: Vec<Limit>,
    /// With `errors` at most [`KEPT`] bytes, from the beginning.
    pub output: Vec<u8>,
    pub errors: Vec<u8>,
    /// What was built. `None` if nothing was wanted, or if the program did not
    /// end with 0.
    pub file: Option<Result<Vec<u8>, NoFile>>,
    /// What a [`Kind::Telling`] wrote to the service, and whether that is not all
    /// of it: [`TOLD`].
    pub told: (Vec<u8>, bool),
    /// The first files of a tree that are new or changed, and how many
    /// there are. Nothing is known if the program did not end by itself.
    pub left: (Vec<Left>, u64),
    pub duration: Duration,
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
    kind: Kind,
    /// Only the starter writes here.
    file: PipeReader,
    /// For a program of [`Kind::Telling`].
    told: Option<PipeReader>,
}

impl Sandbox {
    /// Gives the program its input, waits for its end, and ends all else that
    /// runs inside.
    pub fn run(self, input: &[u8], time: Duration) -> Result<Outcome, Error> {
        self.run_unless(None, input, time)
    }

    /// The same, but all ends at once if it has to `stop`.
    pub fn run_unless(
        mut self,
        stop: Option<&Stop>,
        input: &[u8],
        time: Duration,
    ) -> Result<Outcome, Error> {
        let start = Instant::now();
        let files = self.take_files().ok_or(Error::Invalid)?;
        let file = self.file.try_clone().map_err(Error::Failed)?;
        let told = self.told.take();
        let mut pipes = Pipes::new(files, file, told, input).map_err(Error::Failed)?;
        let mut file = None;
        let mut here = false;
        // Whether the starter should ask the program where it is, and whether it did.
        let (mut asks, mut asked) = (false, false);
        let (ended, duration) = loop {
            let all = if asks { time + ASKED } else { time };
            let Some(left) = all.checked_sub(start.elapsed()) else {
                if self.kind.is_tree() && here && !asks {
                    asks = true;
                    // If that is not possible, there is nothing to wait for.
                    if send_abort(&self.channel).is_ok() {
                        continue;
                    }
                }
                break (Ended::Timeout, None);
            };
            let mut others = vec![self.channel.as_fd()];
            others.extend(stop.map(AsFd::as_fd));
            pipes.wait(&others, left).map_err(Error::Failed)?;
            if stop.is_some_and(Stop::is_asked) {
                let _ = self.end();
                return Err(Error::Stopped);
            }
            match receive_report(&self.channel) {
                // If there is a report, the program ended by itself before that.
                Received::Nothing if pipes.is_cut() && asks => {
                    break (Ended::Timeout, None);
                }
                Received::Nothing if pipes.is_cut() => {
                    break (Ended::Limit(Limit::Output), None);
                }
                Received::Nothing => {}
                Received::Report(Report::Here) if !here => here = true,
                Received::Report(Report::Asked) if asks && !asked => asked = true,
                // One that had ended before that keeps its own end.
                Received::Report(Report::Exit(..) | Report::Signal(..)) if asked => {
                    break (Ended::Timeout, None);
                }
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
        let group = self.processes.as_ref().map(|all| &all.group);
        let memory = group.is_some_and(Group::memory_was_used_up);
        let processes = group.is_some_and(Group::processes_were_used_up);
        let mut ended = match ended {
            // The kernel ends the program, and seldom the starter.
            Ended::Signal(9) | Ended::StarterLost if memory => Ended::Limit(Limit::Memory),
            Ended::Signal(SIGXFSZ) => Ended::Limit(Limit::FileSize),
            other => other,
        };

        // A child can hold the output open for ever, so it does not decide.
        // If the kernel cannot end it now, the answer does not wait for that.
        let _ = self.end();
        let rest = Instant::now();
        while let Some(left) = REST.checked_sub(rest.elapsed())
            && !pipes.are_over()
        {
            pipes.wait(&[], left).map_err(Error::Failed)?;
        }
        let cut = pipes.is_cut();
        let file = match file {
            Some(Ok(size)) if pipes.file.kept.len() == size as usize && !pipes.file.cut => {
                Some(Ok(pipes.file.kept))
            }
            Some(Err(reason)) => Some(Err(reason)),
            None if !matches!(self.kind, Kind::Build(_)) || ended != Ended::Exit(0) => None,
            // The starter said something that is not so.
            _ => {
                ended = Ended::StarterLost;
                None
            }
        };
        let (file, left) = match (&self.kind, file) {
            (Kind::Tree | Kind::Telling, Some(Ok(list))) => (None, left::read(&list)),
            (Kind::Tree | Kind::Telling, _) => (None, (Vec::new(), 0)),
            // A file counts only beside the end that it belongs to.
            (_, file) => (file.filter(|_| ended == Ended::Exit(0)), (Vec::new(), 0)),
        };
        let reached = [
            (memory, Limit::Memory),
            (processes, Limit::Processes),
            (cut, Limit::Output),
        ]
        .into_iter()
        .filter(|(is_so, limit)| *is_so && ended != Ended::Limit(*limit))
        .map(|(_, limit)| limit)
        .collect();
        Ok(Outcome {
            file,
            told: pipes
                .told
                .map_or_else(Default::default, |told| (told.kept, told.cut)),
            left,
            ended,
            reached,
            output: pipes.output.kept,
            errors: pipes.errors.kept,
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
    /// How much of the two may still come.
    room: usize,
    file: Kept,
    file_room: usize,
    told: Option<Kept>,
    told_room: usize,
}

impl<'a> Pipes<'a> {
    fn new(
        (to, output, errors): Files,
        file: PipeReader,
        told: Option<PipeReader>,
        input: &'a [u8],
    ) -> io::Result<Pipes<'a>> {
        let told = told.map(|told| without_waiting(told.into()));
        Ok(Pipes {
            input: Some((without_waiting(to.into())?, input)),
            output: Kept::new(without_waiting(output.into())?),
            errors: Kept::new(without_waiting(errors.into())?),
            room: KEPT,
            file: Kept::new(without_waiting(file.into())?),
            file_room: LARGEST as usize,
            told: told.transpose()?.map(Kept::new),
            told_room: TOLD,
        })
    }

    fn are_over(&self) -> bool {
        self.all().all(|kept| kept.from.is_none())
    }

    fn all(&self) -> impl Iterator<Item = &Kept> {
        [&self.output, &self.errors, &self.file]
            .into_iter()
            .chain(&self.told)
    }

    /// Whether some of the output or errors was left out.
    fn is_cut(&self) -> bool {
        self.output.cut || self.errors.cut
    }

    /// Waits until something can be done, and does it. Also ends if there is
    /// something to read from one of the `others`.
    fn wait(&mut self, others: &[BorrowedFd], time: Duration) -> io::Result<()> {
        let mut files = Vec::with_capacity(7);
        for other in others {
            files.push(PollFd::new(other, PollFlags::IN));
        }
        for kept in self.all() {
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
        drop(files);

        // None of these waits, so it does no harm to try all.
        self.output.read(&mut self.room);
        self.errors.read(&mut self.room);
        self.file.read(&mut self.file_room);
        if let Some(told) = &mut self.told {
            told.read(&mut self.told_room);
        }
        self.write();
        Ok(())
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
    cut: bool,
}

impl Kept {
    fn new(from: File) -> Kept {
        Kept {
            from: Some(from),
            kept: Vec::new(),
            cut: false,
        }
    }

    fn read(&mut self, room: &mut usize) {
        let Some(from) = &mut self.from else {
            return;
        };
        let mut bytes = [0; 65536];
        match from.read(&mut bytes) {
            Ok(0) => self.from = None,
            Ok(size) => {
                let fits = size.min(*room);
                *room -= fits;
                self.kept.extend_from_slice(&bytes[..fits]);
                self.cut |= fits < size;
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
