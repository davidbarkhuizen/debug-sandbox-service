//! The one thread that starts all sandboxes.
//!
//! `bwrap --die-with-parent` follows the thread that started it, and not the
//! process. So this thread lives as long as the service. It is also the only
//! place where an open file is passed on, so that none gets into another
//! sandbox that starts at the same moment.

use std::ffi::OsStr;
use std::fs::File;
use std::io;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rustix::io::{FdFlags, fcntl_setfd};

use crate::files::is_name;

use super::channel::{self, Task, Wanted, in_memory, send_task};
use super::groups::Groups;
use super::{Error, Kind, Order, Processes, Sandbox, bwrap, filter};

/// Held while a file can be passed on. The service has one [`Spawner`], but two
/// in one process would otherwise get the files of each other into their
/// sandboxes.
static PASSING: Mutex<()> = Mutex::new(());

/// What the thread is told.
pub(super) enum Message {
    Start(Box<Order>, SyncSender<Result<Sandbox, Error>>),
    /// Processes that did not end at once.
    Left(Processes),
    End,
}

/// How often those are tried again.
const AGAIN: Duration = Duration::from_millis(20);

/// Starts sandboxes, from any thread. When it is dropped, all sandboxes that
/// it started end.
#[derive(Debug)]
pub struct Spawner {
    messages: Sender<Message>,
    /// `None` only while this is dropped.
    thread: Option<JoinHandle<()>>,
}

impl Spawner {
    /// `bwrap` is the path of that program: [`super::BWRAP`]. `starter` is that
    /// of this service, `/proc/self/exe`. It is read only now, so a newer
    /// version that takes its place later does not matter.
    pub fn new(bwrap: &Path, starter: &Path, groups: Groups) -> io::Result<Spawner> {
        let (messages, receiver) = channel();
        let start = Start {
            bwrap: PathBuf::from(bwrap),
            starter: in_memory("starter", &std::fs::read(starter)?)?,
            filter: in_memory("filter", &filter::program())?,
            groups,
            messages: messages.clone(),
        };
        let thread = thread::Builder::new()
            .name("spawner".into())
            .spawn(move || serve(start, &receiver))?;
        Ok(Spawner {
            messages,
            thread: Some(thread),
        })
    }

    /// Starts a program in a sandbox of its own. If there can be no sandbox, or
    /// no limits for it, nothing is started.
    pub fn start(&self, order: Order) -> Result<Sandbox, Error> {
        let (answer, result) = sync_channel(1);
        self.messages
            .send(Message::Start(Box::new(order), answer))
            .map_err(|_| Error::Ended)?;
        result.recv().map_err(|_| Error::Ended)?
    }
}

impl Drop for Spawner {
    fn drop(&mut self) {
        // Both fail only if that thread panicked, and then all has ended.
        let _ = self.messages.send(Message::End);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn serve(start: Start, messages: &Receiver<Message>) {
    let mut left: Vec<Processes> = Vec::new();
    loop {
        let message = if left.is_empty() {
            messages.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            messages.recv_timeout(AGAIN)
        };
        // None of them is waited for, as others want to start.
        left.retain_mut(|processes| !processes.try_end());
        match message {
            // If nobody waits for the answer, the sandbox ends as it is dropped.
            Ok(Message::Start(order, answer)) => drop(answer.send(start.start(&order))),
            Ok(Message::Left(processes)) => left.push(processes),
            Err(RecvTimeoutError::Timeout) => {}
            // The groups are dropped here, which ends all sandboxes.
            Ok(Message::End) | Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// What is needed for each start.
struct Start {
    bwrap: PathBuf,
    starter: File,
    filter: File,
    groups: Groups,
    messages: Sender<Message>,
}

impl Start {
    fn start(&self, order: &Order) -> Result<Sandbox, Error> {
        if !self.bwrap.exists() {
            return Err(Error::Missing);
        }
        let task = task(order)?;
        // Opened anew, as `bwrap` reads them from where the files stand.
        let starter = File::open(path_of(&self.starter)).map_err(Error::Failed)?;
        let filter = File::open(path_of(&self.filter)).map_err(Error::Failed)?;
        let arguments = bwrap::arguments(order, starter.as_raw_fd(), filter.as_raw_fd())?;
        let arguments = in_memory("arguments", &arguments).map_err(Error::Failed)?;
        let launched = self.launch(order, [starter, filter, arguments], &task);
        launched.map_err(Error::Failed)
    }

    fn launch(
        &self,
        order: &Order,
        // For `bwrap`. The last are its arguments.
        files: [File; 3],
        task: &[u8],
    ) -> io::Result<Sandbox> {
        let group = self.groups.group(order.limits)?;
        let (channel, theirs) = channel::pair()?;
        let (messages, say) = io::pipe()?;
        let (read, input) = io::pipe()?;
        let (output, write) = io::pipe()?;
        let (errors, write_errors) = io::pipe()?;
        let (file, write_file) = io::pipe()?;
        let (told, tell) = match order.kind {
            Kind::Telling => io::pipe().map(|(told, tell)| (Some(told), Some(tell)))?,
            _ => (None, None),
        };
        // It waits in the socket until the starter takes it.
        send_task(
            &channel,
            task,
            [
                tell.as_ref().map_or(read.as_fd(), AsFd::as_fd),
                write.as_fd(),
                write_errors.as_fd(),
                write_file.as_fd(),
            ],
        )?;

        // This service goes into the group, and then becomes `bwrap`.
        let mut command = Command::new(path_of(&self.starter));
        command
            .arg("enter")
            .arg(group.path())
            .arg(&self.bwrap)
            .arg("--args")
            .arg(files[2].as_raw_fd().to_string())
            .args(["--", bwrap::STARTER, "starter"])
            // A program inside can read both of `bwrap`, in `/proc/1`.
            .env_clear()
            .current_dir("/")
            .stdin(theirs)
            .stdout(Stdio::null())
            .stderr(say);

        // Nothing is guarded but the moment, so a panic of another thread is no
        // harm.
        let passing = PASSING.lock().unwrap_or_else(|broken| broken.into_inner());
        // Whoever started the service can have left files open for its children.
        // The service's own are marked from the beginning, and this does no harm
        // to them.
        close_fds::set_fds_cloexec(3, &[]);
        // Passed on from here until they are dropped. `bwrap` closes its own once
        // it has read them.
        for file in &files {
            fcntl_setfd(file, FdFlags::empty())?;
        }
        let child = command.spawn();
        drop(files);
        drop(passing);

        Ok(Sandbox {
            processes: Some(Processes {
                child: child?,
                group,
            }),
            spawner: self.messages.clone(),
            channel,
            messages,
            files: Some((input, output, errors)),
            kind: order.kind.clone(),
            file,
            told,
        })
    }
}

/// A path by which an open file can be opened again, or run.
fn path_of(file: &File) -> String {
    format!("/proc/self/fd/{}", file.as_raw_fd())
}

/// What the starter gets, as bytes.
fn task(order: &Order) -> Result<Vec<u8>, Error> {
    let is_variable = |name: &OsStr| !name.is_empty() && !name.as_bytes().contains(&b'=');
    if !order.environment.iter().all(|(name, _)| is_variable(name)) {
        return Err(Error::Invalid);
    }
    if let Kind::Build(build) = &order.kind
        && !build.output.to_str().is_some_and(is_name)
    {
        return Err(Error::Invalid);
    }
    // One of the order takes the place of this one.
    let mut environment = vec![("PATH".into(), "/usr/bin".into())];
    environment.extend(order.environment.iter().cloned());
    let task = Task {
        program: order.program.clone(),
        arguments: order.arguments.clone(),
        environment,
        wanted: match &order.kind {
            Kind::Program => Wanted::Nothing,
            Kind::Build(build) => Wanted::File(build.output.clone()),
            Kind::Tree | Kind::Telling => Wanted::List,
        },
    };
    task.to_bytes().ok_or(Error::Invalid)
}
