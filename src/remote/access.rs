//! What the SSH server runs for a client on another machine, as its only command.
//!
//! It prints what is in the file of the service, and prints it again each time
//! that changes. The client at the other end is not trusted: nothing that it sends
//! is even read. `docs/spec.md` describes the lines, as `connect` reads them.

use std::fs::File;
use std::io::{self, Read};
use std::os::fd::AsFd;
use std::path::Path;
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::{FileType, Mode, OFlags, fstat, open};
use rustix::io::Errno;
use serde_json::{Value, json};

/// Where the unit of the system has it.
pub const FILE: &str = "/run/debug-sandbox-service/service.json";

/// How often the file is looked at. Waiting for changes would save little: the
/// folder goes and comes with the service, so that would have to begin anew.
pub const EVERY: Duration = Duration::from_millis(500);

/// The longest line, and the most that is read of the file.
const MOST: usize = super::LONGEST;

/// If a pipe or a socket has room at all, it takes as much without waiting.
const PIECE: usize = 4096;

/// Runs until nobody can read `output` any more. That is noticed at once, also
/// while nothing changes: Linux tells it of a pipe and of a socket.
///
/// However slowly the client reads, this keeps no more than the line that it has
/// begun, and the newest one. What came between them is left out.
pub fn run(file: &Path, output: impl AsFd, every: Duration) -> io::Result<()> {
    let mut newest = line(file);
    let mut next = Instant::now() + every;
    // The last line that was begun, and what of it is not written yet.
    let mut told = String::new();
    let mut rest = 0;
    loop {
        let now = Instant::now();
        if now >= next {
            newest = line(file);
            next = now + every;
        }
        let wanted = if rest > 0 || told != newest {
            PollFlags::OUT
        } else {
            // The end of the connection is told without being asked for.
            PollFlags::empty()
        };
        let mut client = [PollFd::new(&output, wanted)];
        let time = Timespec::try_from(next - now).ok();
        match poll(&mut client, time.as_ref()) {
            Ok(_) => {}
            Err(Errno::INTR) => continue,
            Err(error) => return Err(error.into()),
        }
        let ready = client[0].revents();
        if ready.intersects(PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL) {
            return Ok(());
        }
        if ready.contains(PollFlags::OUT) {
            if rest == 0 {
                told.clone_from(&newest);
                rest = told.len();
            }
            let piece = &told.as_bytes()[told.len() - rest..];
            match rustix::io::write(&output, &piece[..rest.min(PIECE)]) {
                Ok(written) => rest -= written,
                Err(Errno::INTR | Errno::AGAIN) => {}
                Err(Errno::PIPE) => return Ok(()),
                Err(error) => return Err(error.into()),
            }
        }
    }
}

/// The line for what is there now.
fn line(file: &Path) -> String {
    let problem = match read(file) {
        Ok(service) => {
            let line = format!("{}\n", json!({ "service": service }));
            if line.len() <= MOST {
                return line;
            }
            "the file of the service is too large".into()
        }
        Err(problem) => problem,
    };
    format!("{}\n", json!({ "service": null, "problem": problem }))
}

/// `None` if there is no service. An error says what is wrong, and nothing of what
/// is in the file.
fn read(file: &Path) -> Result<Option<Value>, String> {
    // The account of the service can put anything there, if a program got out.
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let failed = |error| format!("the file of the service cannot be read: {error}");
    let file = match open(file, flags, Mode::empty()) {
        Ok(file) => file,
        Err(Errno::NOENT) => return Ok(None),
        Err(error) => return Err(failed(error)),
    };
    let about = fstat(&file).map_err(failed)?;
    let mut content = Vec::new();
    if FileType::from_raw_mode(about.st_mode) == FileType::RegularFile {
        File::from(file)
            .take(MOST as u64)
            .read_to_end(&mut content)
            .map_err(|error| format!("the file of the service cannot be read: {error}"))?;
    }
    // The service puts a whole file in the place of the old one. So this is never
    // half of one.
    serde_json::from_slice(&content)
        .ok()
        .filter(|service: &Value| service["address"].is_string() && service["secret"].is_string())
        .map(Some)
        .ok_or_else(|| "the file of the service is not as a service writes it".into())
}
