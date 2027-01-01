//! The channel between the service and the starter: a pair of sockets, as a
//! program can open a pipe of another process through `/proc`.
//!
//! The service sends one order. The starter says that it is there, and later
//! how the program ended. **What comes from the starter is untrusted:** it is
//! short, has one of a few forms, or counts as nothing.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, IoSlice, IoSliceMut, Read, Seek, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::time::Duration;

use rustix::cmsg_space;
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, memfd_create};
use rustix::net::{
    AddressFamily, RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
    SendAncillaryMessage, SendFlags, SocketFlags, SocketType, recv, recvmsg, send, sendmsg,
    socketpair,
};

/// No message of the starter is longer.
const LONGEST: usize = 64;

/// Two ends. Each message arrives whole or not at all.
pub fn pair() -> io::Result<(OwnedFd, OwnedFd)> {
    Ok(socketpair(
        AddressFamily::UNIX,
        SocketType::SEQPACKET,
        SocketFlags::CLOEXEC,
        None,
    )?)
}

/// A file without a name, in memory, to be read from its beginning. Nobody can
/// change it any more, also not through `/proc`: the starter in it is used for
/// all sandboxes.
pub fn in_memory(name: &str, content: &[u8]) -> io::Result<File> {
    let mut file = File::from(memfd_create(
        name,
        MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING,
    )?);
    file.write_all(content)?;
    fcntl_add_seals(
        &file,
        SealFlags::SEAL | SealFlags::WRITE | SealFlags::GROW | SealFlags::SHRINK,
    )?;
    file.rewind()?;
    Ok(file)
}

/// What the starter is to start.
#[derive(Debug, PartialEq)]
pub struct Task {
    pub program: OsString,
    pub arguments: Vec<OsString>,
    pub environment: Vec<(OsString, OsString)>,
}

impl Task {
    /// The number of arguments, the program, the arguments, and names and
    /// values, with a zero byte after each. `None` if one has such a byte.
    pub fn to_bytes(&self) -> Option<Vec<u8>> {
        let count = self.arguments.len().to_string();
        let mut texts = vec![OsStr::new(&count), &self.program];
        texts.extend(self.arguments.iter().map(OsString::as_os_str));
        for (name, value) in &self.environment {
            texts.extend([name.as_os_str(), value.as_os_str()]);
        }
        let mut bytes = Vec::new();
        for text in texts.into_iter().map(OsStr::as_bytes) {
            if text.contains(&0) {
                return None;
            }
            bytes.extend_from_slice(text);
            bytes.push(0);
        }
        Some(bytes)
    }

    fn from_bytes(bytes: &[u8]) -> Option<Task> {
        let mut texts = bytes
            .strip_suffix(&[0])?
            .split(|byte| *byte == 0)
            .map(|text| OsString::from_vec(text.to_vec()));
        let count: usize = texts.next()?.to_str()?.parse().ok()?;
        let program = texts.next()?;
        let arguments: Vec<_> = texts.by_ref().take(count).collect();
        if arguments.len() != count {
            return None;
        }
        let mut environment = Vec::new();
        while let Some(name) = texts.next() {
            environment.push((name, texts.next()?));
        }
        Some(Task {
            program,
            arguments,
            environment,
        })
    }
}

/// Sends the task, with the input, output and errors of the program. The task
/// is a file, as it can be longer than a message.
pub fn send_task(channel: impl AsFd, task: &[u8], files: [BorrowedFd<'_>; 3]) -> io::Result<()> {
    let task = in_memory("task", task)?;
    let [input, output, errors] = files;
    let files = [task.as_fd(), input, output, errors];
    let mut space = [MaybeUninit::uninit(); cmsg_space!(ScmRights(4))];
    let mut control = SendAncillaryBuffer::new(&mut space);
    control.push(SendAncillaryMessage::ScmRights(&files));
    let text = [IoSlice::new(b"task")];
    sendmsg(channel, &text, &mut control, SendFlags::NOSIGNAL)?;
    Ok(())
}

/// The starter's side of [`send_task`].
pub fn receive_task(channel: impl AsFd) -> io::Result<(Task, [OwnedFd; 3])> {
    let mut space = [MaybeUninit::uninit(); cmsg_space!(ScmRights(4))];
    let mut control = RecvAncillaryBuffer::new(&mut space);
    let mut text = [0; 8];
    recvmsg(
        channel,
        &mut [IoSliceMut::new(&mut text)],
        &mut control,
        RecvFlags::CMSG_CLOEXEC,
    )?;
    let mut files = Vec::new();
    for message in control.drain() {
        if let RecvAncillaryMessage::ScmRights(more) = message {
            files.extend(more);
        }
    }
    let [task, input, output, errors] =
        <[OwnedFd; 4]>::try_from(files).map_err(|_| io::ErrorKind::InvalidData)?;
    let mut bytes = Vec::new();
    File::from(task).read_to_end(&mut bytes)?;
    let task = Task::from_bytes(&bytes).ok_or(io::ErrorKind::InvalidData)?;
    Ok((task, [input, output, errors]))
}

/// Why a program did not start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// It is not there, or the loader that it names is not.
    NotFound,
    NotExecutable,
    WrongFormat,
    /// None of these, such as too little memory.
    Other,
}

/// What the starter says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Report {
    /// The starter runs, so the sandbox works. Nothing else does yet.
    Here,
    Exit(u8, Duration),
    Signal(u8, Duration),
    NotStarted(Reason),
}

impl Report {
    fn to_text(self) -> String {
        match self {
            Report::Here => "here".into(),
            Report::Exit(code, time) => format!("exit {code} {}", time.as_millis()),
            Report::Signal(number, time) => format!("signal {number} {}", time.as_millis()),
            Report::NotStarted(reason) => format!("not-started {reason:?}"),
        }
    }

    fn from_text(text: &[u8]) -> Option<Report> {
        let text = std::str::from_utf8(text).ok()?;
        let words: Vec<_> = text.split(' ').collect();
        let time = |text: &str| Some(Duration::from_millis(text.parse::<u32>().ok()?.into()));
        Some(match words[..] {
            ["here"] => Report::Here,
            ["exit", code, ms] => Report::Exit(code.parse().ok()?, time(ms)?),
            ["signal", number, ms] => {
                let number = number.parse().ok()?;
                // All that Linux has.
                if !(1..=64).contains(&number) {
                    return None;
                }
                Report::Signal(number, time(ms)?)
            }
            ["not-started", reason] => Report::NotStarted(
                [
                    Reason::NotFound,
                    Reason::NotExecutable,
                    Reason::WrongFormat,
                    Reason::Other,
                ]
                .into_iter()
                .find(|known| format!("{known:?}") == reason)?,
            ),
            _ => return None,
        })
    }
}

pub fn send_report(channel: impl AsFd, report: Report) -> io::Result<()> {
    send(channel, report.to_text().as_bytes(), SendFlags::NOSIGNAL)?;
    Ok(())
}

/// What came from the other end.
#[derive(Debug, PartialEq, Eq)]
pub enum Received {
    Nothing,
    Report(Report),
    /// The other end is closed, or sent what no starter sends.
    Lost,
}

/// Takes one message, and does not wait for it.
pub fn receive_report(channel: impl AsFd) -> Received {
    // One byte more, so that a longer message is seen as such.
    let mut text = [0; LONGEST + 1];
    match recv(channel, &mut text, RecvFlags::DONTWAIT) {
        Ok((size, _)) if size <= LONGEST => {
            Report::from_text(&text[..size]).map_or(Received::Lost, Received::Report)
        }
        Err(rustix::io::Errno::AGAIN | rustix::io::Errno::INTR) => Received::Nothing,
        Ok(_) | Err(_) => Received::Lost,
    }
}

#[cfg(test)]
mod tests {
    use std::os::fd::AsRawFd;

    use super::*;

    #[test]
    fn a_report_arrives_as_it_was_sent() {
        let (here, there) = pair().expect("a pair");
        assert_eq!(receive_report(&here), Received::Nothing);
        let time = Duration::from_millis(1234);
        for report in [
            Report::Here,
            Report::Exit(139, time),
            Report::Signal(11, time),
            Report::NotStarted(Reason::WrongFormat),
        ] {
            send_report(&there, report).expect("it is sent");
            assert_eq!(receive_report(&here), Received::Report(report));
        }
        drop(there);
        assert_eq!(receive_report(&here), Received::Lost);
    }

    #[test]
    fn a_file_in_memory_cannot_be_changed() {
        let mut file = in_memory("test", b"first").expect("a file");
        let path = format!("/proc/self/fd/{}", file.as_raw_fd());
        let mut again = File::options().write(true).open(path).expect("opened");
        assert!(again.write_all(b"other").is_err() && again.set_len(0).is_err());
        let mut text = String::new();
        file.read_to_string(&mut text).expect("text");
        assert_eq!(text, "first");
    }

    #[test]
    fn all_else_counts_as_lost() {
        let (here, there) = pair().expect("a pair");
        let long = [b"exit 0 ".as_slice(), &[b'1'; 200_000][..100_000]].concat();
        for text in [
            b"".as_slice(),
            b"exit",
            b"exit 0",
            b"exit 256 1",
            b"exit -1 1",
            b"exit 0 1 ",
            b"exit 0 1\n",
            b"exit 0 1\0",
            b"exit 0 99999999999",
            b"signal 0 1",
            b"signal 65 1",
            b"not-started",
            b"not-started Nothing",
            b"\xff\xfe",
            &long,
        ] {
            send(&there, text, SendFlags::empty()).expect("it is sent");
            assert_eq!(receive_report(&here), Received::Lost, "{text:?}");
        }
    }

    #[test]
    fn a_task_arrives_as_it_was_sent() {
        let task = Task {
            program: "/work/a b".into(),
            arguments: vec!["".into(), "$HOME '\n".into(), OsString::from_vec(vec![255])],
            environment: vec![("A".into(), "".into()), ("B".into(), "=\n".into())],
        };
        let bytes = task.to_bytes().expect("no zero byte");
        let (here, there) = pair().expect("a pair");
        let null = File::open("/dev/null").expect("it is there");
        send_task(&here, &bytes, [null.as_fd(); 3]).expect("it is sent");
        let (received, _) = receive_task(&there).expect("a task");
        assert_eq!(received, task);
    }

    #[test]
    fn a_zero_byte_or_a_part_is_no_task() {
        let mut task = Task {
            program: "a".into(),
            arguments: vec!["b".into()],
            environment: vec![("C".into(), "d".into())],
        };
        let bytes = task.to_bytes().expect("no zero byte");
        for size in 0..bytes.len() {
            // Without its last two texts, it is whole again.
            if size != bytes.len() - 4 {
                assert_eq!(Task::from_bytes(&bytes[..size]), None, "{size}");
            }
        }
        task.environment[0].1 = OsString::from_vec(b"d\0E\0f".to_vec());
        assert_eq!(task.to_bytes(), None);
    }
}
