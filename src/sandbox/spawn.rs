//! The one thread that starts all sandboxes.
//!
//! `bwrap --die-with-parent` follows the thread that started it, and not the
//! process. So this thread lives as long as the service. It is also the only
//! place where an open file is passed on, so that none gets into another
//! sandbox that starts at the same moment.

use std::fs::File;
use std::io::{self, Seek, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::{self, JoinHandle};

use rustix::fs::{MemfdFlags, memfd_create};
use rustix::io::{FdFlags, fcntl_setfd};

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
    /// `bwrap` is the path of that program: [`super::BWRAP`].
    pub fn new(bwrap: &Path) -> io::Result<Spawner> {
        let bwrap = PathBuf::from(bwrap);
        let (requests, receiver) = sync_channel(0);
        let thread = thread::Builder::new()
            .name("spawner".into())
            .spawn(move || serve(&bwrap, &receiver))?;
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

fn serve(bwrap: &Path, requests: &Receiver<Request>) {
    for request in requests {
        // If nobody waits for the answer, the sandbox ends as it is dropped.
        let _ = request.answer.send(start(bwrap, &request.order));
    }
}

fn start(bwrap: &Path, order: &Order) -> Result<Sandbox, Error> {
    let arguments = in_memory(&bwrap::arguments(order)?).map_err(Error::Failed)?;
    let mut command = Command::new(bwrap);
    command
        .arg("--args")
        .arg(arguments.as_raw_fd().to_string())
        .args(bwrap::command(order)?)
        // A program inside can read both of `bwrap`, in `/proc/1`.
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // Nothing is guarded but the moment, so a panic of another thread is no harm.
    let passing = PASSING.lock().unwrap_or_else(|broken| broken.into_inner());
    // Whoever started the service can have left files open for its children. The
    // service's own are marked from the beginning, and this does no harm to them.
    close_fds::set_fds_cloexec(3, &[]);
    // Passed on from here until it is dropped. `bwrap` closes its own once it
    // has read it.
    fcntl_setfd(&arguments, FdFlags::empty()).map_err(|error| Error::Failed(error.into()))?;
    let child = command.spawn();
    drop(arguments);
    drop(passing);

    let child = child.map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => Error::Missing,
        _ => Error::Failed(error),
    })?;
    Ok(Sandbox { child })
}

/// A file without a name, in memory, to be read from its beginning.
fn in_memory(content: &[u8]) -> io::Result<File> {
    let mut file = File::from(memfd_create("arguments", MemfdFlags::CLOEXEC)?);
    file.write_all(content)?;
    file.rewind()?;
    Ok(file)
}
