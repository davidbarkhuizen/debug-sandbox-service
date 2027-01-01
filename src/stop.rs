//! Tells work on another thread that it has to stop.

use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::time::Duration;

use rustix::event::{EventfdFlags, PollFd, PollFlags, Timespec, eventfd, poll};

/// Once it was asked, it stays so. It is a file, so that one wait can be for
/// this and for a sandbox.
#[derive(Debug)]
pub struct Stop(OwnedFd);

impl Stop {
    pub fn new() -> io::Result<Stop> {
        Ok(Stop(eventfd(
            0,
            EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK,
        )?))
    }

    pub fn ask(&self) {
        // It fails only if it was asked as often as 64 bits can count.
        let _ = rustix::io::write(&self.0, &1u64.to_ne_bytes());
    }

    pub fn is_asked(&self) -> bool {
        self.wait(Duration::ZERO)
    }

    /// Waits at most so long. Returns whether the work has to stop.
    pub fn wait(&self, time: Duration) -> bool {
        let mut file = [PollFd::new(&self.0, PollFlags::IN)];
        let time = Timespec::try_from(time).ok();
        // Interrupted by a signal counts as waited.
        poll(&mut file, time.as_ref()).is_ok_and(|ready| ready > 0)
    }
}

impl AsFd for Stop {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.0.as_fd()
    }
}
