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
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::{self, JoinHandle};

use rustix::io::{FdFlags, fcntl_setfd};

use crate::files::is_name;

use super::channel::{self, Task, in_memory, send_task};
use super::{Error, Order, Sandbox, bwrap};

/// Held while a file can be passed on. The service has one [`Spawner`], but two
/// in one process would otherwise get the files of each other into their
/// sandboxes.
static PASSING: Mutex<()> = Mutex::new(());

struct Request {
    order: Order,
    answer: SyncSender<Result<Sandbox, Error>>,
}

/// Starts sandboxes, from any thread. When it is dropped, all sandboxes that
/// it started end.
#[derive(Debug)]
pub struct Spawner {
    /// `None` only while this is dropped.
    requests: Option<SyncSender<Request>>,
    thread: Option<JoinHandle<()>>,
}

impl Spawner {
    /// `bwrap` is the path of that program: [`super::BWRAP`]. `starter` is that
    /// of this service, `/proc/self/exe`. It is read only now, so a newer
    /// version that takes its place later does not matter.
    pub fn new(bwrap: &Path, starter: &Path) -> io::Result<Spawner> {
        let bwrap = PathBuf::from(bwrap);
        let starter = in_memory("starter", &std::fs::read(starter)?)?;
        let (requests, receiver) = sync_channel(0);
        let thread = thread::Builder::new()
            .name("spawner".into())
            .spawn(move || serve(&bwrap, &starter, &receiver))?;
        Ok(Spawner {
            requests: Some(requests),
            thread: Some(thread),
        })
    }

    /// Starts a program in a sandbox of its own. If there can be no sandbox,
    /// nothing is started.
    pub fn start(&self, order: Order) -> Result<Sandbox, Error> {
        let (answer, result) = sync_channel(1);
        let requests = self.requests.as_ref().ok_or(Error::Ended)?;
        requests
            .send(Request { order, answer })
            .map_err(|_| Error::Ended)?;
        result.recv().map_err(|_| Error::Ended)?
    }
}

impl Drop for Spawner {
    fn drop(&mut self) {
        self.requests = None;
        if let Some(thread) = self.thread.take() {
            // It cannot be helped here if that thread panicked.
            let _ = thread.join();
        }
    }
}

fn serve(bwrap: &Path, starter: &File, requests: &Receiver<Request>) {
    for request in requests {
        // If nobody waits for the answer, the sandbox ends as it is dropped.
        let _ = request.answer.send(start(bwrap, starter, &request.order));
    }
}

fn start(bwrap: &Path, starter: &File, order: &Order) -> Result<Sandbox, Error> {
    let task = task(order)?;
    // Opened anew, as `bwrap` reads it from where the file stands.
    let starter = File::open(format!("/proc/self/fd/{}", starter.as_raw_fd()));
    let starter = starter.map_err(Error::Failed)?;
    let arguments = bwrap::arguments(order, starter.as_raw_fd())?;
    let arguments = in_memory("arguments", &arguments).map_err(Error::Failed)?;
    launch(bwrap, starter, arguments, &task, order.build.is_some()).map_err(|error| {
        match error.kind() {
            io::ErrorKind::NotFound => Error::Missing,
            _ => Error::Failed(error),
        }
    })
}

/// What the starter gets, as bytes.
fn task(order: &Order) -> Result<Vec<u8>, Error> {
    let is_variable = |name: &OsStr| !name.is_empty() && !name.as_bytes().contains(&b'=');
    if !order.environment.iter().all(|(name, _)| is_variable(name)) {
        return Err(Error::Invalid);
    }
    if let Some(build) = &order.build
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
        output: order.build.as_ref().map(|build| build.output.clone()),
    };
    task.to_bytes().ok_or(Error::Invalid)
}

fn launch(
    bwrap: &Path,
    starter: File,
    arguments: File,
    task: &[u8],
    wants_file: bool,
) -> io::Result<Sandbox> {
    let (channel, theirs) = channel::pair()?;
    let (messages, say) = io::pipe()?;
    let (read, input) = io::pipe()?;
    let (output, write) = io::pipe()?;
    let (errors, write_errors) = io::pipe()?;
    let (file, write_file) = io::pipe()?;
    // It waits in the socket until the starter takes it.
    send_task(
        &channel,
        task,
        [
            read.as_fd(),
            write.as_fd(),
            write_errors.as_fd(),
            write_file.as_fd(),
        ],
    )?;

    let mut command = Command::new(bwrap);
    command
        .arg("--args")
        .arg(arguments.as_raw_fd().to_string())
        .args(["--", bwrap::STARTER, "starter"])
        // A program inside can read both of `bwrap`, in `/proc/1`.
        .env_clear()
        .current_dir("/")
        .stdin(theirs)
        .stdout(Stdio::null())
        .stderr(say);

    // Nothing is guarded but the moment, so a panic of another thread is no harm.
    let passing = PASSING.lock().unwrap_or_else(|broken| broken.into_inner());
    // Whoever started the service can have left files open for its children. The
    // service's own are marked from the beginning, and this does no harm to them.
    close_fds::set_fds_cloexec(3, &[]);
    // Passed on from here until they are dropped. `bwrap` closes its own once it
    // has read them.
    fcntl_setfd(&arguments, FdFlags::empty())?;
    fcntl_setfd(&starter, FdFlags::empty())?;
    let child = command.spawn();
    drop((arguments, starter));
    drop(passing);

    Ok(Sandbox {
        child: child?,
        channel,
        messages,
        files: Some((input, output, errors)),
        wants_file,
        file,
    })
}
