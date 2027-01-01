//! The `ssh` of the system, as `connect` starts it. It ends with `connect`, also if
//! that is killed, and never asks a question.
//!
//! The user's own configuration says where the machine is and which key and
//! certificate to use. What could make another kind of connection is set here, as
//! options of a command count before all files.

use std::ffi::OsString;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::process::{CommandExt, parent_id};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::io::Errno;
use rustix::process::{Signal, set_parent_process_death_signal};

use crate::stop::Stop;

/// Each is `-o`. Where it says what a usual setting is, a file could say another.
const OPTIONS: [&str; 31] = [
    // No questions: of a key with a passphrase, `ssh-agent` has to take care.
    "BatchMode=yes",
    "PreferredAuthentications=publickey",
    "PubkeyAuthentication=yes",
    // Else all keys of ssh-agent are tried first, and the server shuts out the client.
    "IdentitiesOnly=yes",
    // The machine has to show a certificate of an authority that is known here.
    "StrictHostKeyChecking=yes",
    "HostKeyAlgorithms=*-cert-v01@openssh.com",
    "NoHostAuthenticationForLocalhost=no",
    "VerifyHostKeyDNS=no",
    "KnownHostsCommand=none",
    // One process, with a connection of its own, which ends with it.
    "ControlMaster=no",
    "ControlPath=none",
    "ControlPersist=no",
    "ForkAfterAuthentication=no",
    "ProxyCommand=none",
    "ProxyJump=none",
    // It has one channel for `access`, and one port.
    "SessionType=default",
    "RemoteCommand=none",
    "ExitOnForwardFailure=yes",
    "ForwardAgent=no",
    "ForwardX11=no",
    "Tunnel=no",
    // Nothing is changed or started here.
    "UpdateHostKeys=no",
    "AddKeysToAgent=no",
    "PermitLocalCommand=no",
    // What ends a connection that is silent, or never comes to be.
    "ConnectTimeout=10",
    "ConnectionAttempts=1",
    "ServerAliveInterval=10",
    "ServerAliveCountMax=2",
    // So that the reasons are told, and no more.
    "LogLevel=INFO",
    "VisualHostKey=no",
    "CanonicalizeHostname=no",
];

/// The most that is kept of what `ssh` says: its last words.
const SAID: usize = 4_000;

/// For `ssh -G`, which only reads files.
const READING: Duration = Duration::from_secs(10);

/// For one that has closed its output, to end by itself.
const ENDING: Duration = Duration::from_secs(2);

/// How to reach the machine.
#[derive(Clone, Debug)]
pub struct Ssh {
    pub program: PathBuf,
    /// This program, for [`with_parent`].
    pub starter: PathBuf,
    /// Instead of the user's own file, and that of the system.
    pub config: Option<PathBuf>,
    pub account: String,
    /// By [`crate::files::is_name`], as `account`. So neither is an option.
    pub machine: String,
    pub port: u16,
}

/// What came while [`Running::next`] waited.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Output(Vec<u8>),
    /// Nothing, or only an error message, which is kept.
    Nothing,
    /// It has closed its output, or ended.
    End,
    Stop,
}

impl Ssh {
    fn arguments(&self) -> Vec<OsString> {
        let mut arguments: Vec<OsString> = vec!["-T".into()];
        if let Some(config) = &self.config {
            arguments.extend(["-F".into(), config.into()]);
        }
        for option in OPTIONS {
            arguments.extend(["-o".into(), option.into()]);
        }
        let port = self.port;
        arguments.extend(["-L".into(), forwarded(port).into()]);
        arguments.extend(["-l".into(), (&self.account).into()]);
        arguments.extend(["--".into(), (&self.machine).into()]);
        arguments
    }

    /// Connects. What the other machine prints comes from [`Running::next`].
    pub fn start(&self) -> io::Result<Running> {
        self.run(&[])
    }

    /// The certificates that `ssh` would use, each with its path and content, by
    /// what it says of its configuration. An error is for the user.
    pub fn certificates(&self, stop: &Stop) -> Result<Vec<(String, String)>, String> {
        let failed = |error: io::Error| format!("ssh cannot be started: {error}");
        let mut running = self.run(&["-G"]).map_err(failed)?;
        let (end, mut output) = (Instant::now() + READING, Vec::new());
        loop {
            let left = end.saturating_duration_since(Instant::now());
            match running.next(stop, left).map_err(failed)? {
                Event::Output(piece) => output.extend(piece),
                Event::Nothing if !left.is_zero() => {}
                Event::End => break,
                Event::Nothing | Event::Stop => {
                    return Err("ssh does not read its configuration in time".into());
                }
            }
        }
        let (status, said) = running.end();
        if !status.ends_with(" 0") {
            let said = said.join("; ");
            return Err(format!("ssh refuses its configuration: {said}"));
        }
        let output = String::from_utf8_lossy(&output);
        let all = |wanted: &str| -> Vec<&str> {
            let lines = output.lines().filter_map(|line| line.split_once(' '));
            lines
                .filter(|(name, _)| *name == wanted)
                .map(|(_, value)| value)
                .collect()
        };
        // All of them are added up, so none can be turned off here.
        let others = ["remoteforward", "dynamicforward"].map(|name| all(name).len());
        if all("localforward").len() != 1 || others != [0, 0] {
            return Err(format!(
                "the configuration of ssh forwards more ports for {}. \
                 Remove LocalForward, RemoteForward and DynamicForward there",
                self.machine
            ));
        }
        let beside = all("identityfile").into_iter();
        let beside = beside.map(|path| format!("{path}-cert.pub"));
        let named = all("certificatefile").into_iter().map(str::to_owned);
        let paths = named.chain(beside).map(|path| in_home(&path));
        Ok(paths
            .filter_map(|path| Some((clean(&path), read(Path::new(&path))?)))
            .collect())
    }

    fn run(&self, first: &[&str]) -> io::Result<Running> {
        let child = Command::new(&self.starter)
            .arg("with-parent")
            .arg(std::process::id().to_string())
            .arg(&self.program)
            .args(first)
            .args(self.arguments())
            // No window that asks for a passphrase either.
            .env_remove("SSH_ASKPASS")
            .env("SSH_ASKPASS_REQUIRE", "never")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        Ok(Running {
            child,
            said: Vec::new(),
        })
    }
}

/// An `ssh` that runs. It is killed when this is dropped.
#[derive(Debug)]
pub struct Running {
    child: Child,
    said: Vec<u8>,
}

impl Running {
    /// Waits at most so long for something to happen.
    pub fn next(&mut self, stop: &Stop, time: Duration) -> io::Result<Event> {
        let Some(output) = &self.child.stdout else {
            return Ok(Event::End);
        };
        let mut files = vec![stop.as_fd(), output.as_fd()];
        files.extend(self.child.stderr.as_ref().map(AsFd::as_fd));
        let ready = ready(&files, time)?;
        if ready[0] {
            return Ok(Event::Stop);
        }
        if ready.get(2) == Some(&true) {
            self.listen()?;
        }
        if !ready[1] {
            return Ok(Event::Nothing);
        }
        let mut piece = vec![0; 16 * 1024];
        let length = match rustix::io::read(self.child.stdout.as_ref().expect("seen"), &mut piece) {
            Err(Errno::INTR) => return Ok(Event::Nothing),
            length => length?,
        };
        piece.truncate(length);
        Ok(if length == 0 {
            self.child.stdout = None;
            Event::End
        } else {
            Event::Output(piece)
        })
    }

    /// Reads once what it says to the user. This is called when something is there.
    fn listen(&mut self) -> io::Result<()> {
        let Some(errors) = &self.child.stderr else {
            return Ok(());
        };
        let mut piece = [0; 4096];
        match rustix::io::read(errors, &mut piece) {
            Ok(0) => self.child.stderr = None,
            Ok(length) => {
                self.said.extend(&piece[..length]);
                let more = self.said.len().saturating_sub(SAID);
                self.said.drain(..more);
            }
            Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    /// How it ended, and its last lines. One that has closed its output and goes on
    /// is killed after a while.
    pub fn end(mut self) -> (String, Vec<String>) {
        let end = Instant::now() + ENDING;
        while let Some(errors) = &self.child.stderr {
            let left = end.saturating_duration_since(Instant::now());
            let is_ready = ready(&[errors.as_fd()], left).is_ok_and(|ready| ready[0]);
            if left.is_zero() || (is_ready && self.listen().is_err()) {
                break;
            }
        }
        let _ = self.child.kill();
        let status = match self.child.wait() {
            Ok(status) => match status.code() {
                Some(code) => format!("ssh ended with {code}"),
                None => "ssh was killed".into(),
            },
            Err(error) => format!("ssh is lost: {error}"),
        };
        let said = String::from_utf8_lossy(&self.said);
        let lines = said.lines().map(clean).filter(|line| !line.is_empty());
        let lines: Vec<_> = lines.collect();
        let last = lines.len().saturating_sub(10);
        (status, lines[last..].to_vec())
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        // An error if it has ended, which is as good.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Which of the files have something to read, or have ended.
fn ready(files: &[BorrowedFd<'_>], time: Duration) -> io::Result<Vec<bool>> {
    let mut wanted: Vec<_> = files
        .iter()
        .map(|file| PollFd::new(file, PollFlags::IN))
        .collect();
    let time = Timespec::try_from(time).ok();
    match poll(&mut wanted, time.as_ref()) {
        Ok(_) | Err(Errno::INTR) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(wanted
        .iter()
        .map(|file| !file.revents().is_empty())
        .collect())
}

/// The hidden command `with-parent`: becomes another program, which Linux kills
/// when the process with this number ends, its parent. Only so, no `ssh` is left
/// after `connect` was killed.
pub fn with_parent(arguments: &[OsString]) -> ExitCode {
    let [parent, program, arguments @ ..] = arguments else {
        return ExitCode::FAILURE;
    };
    let error = match set_parent_process_death_signal(Some(Signal::KILL)) {
        // It was gone before that.
        Ok(()) if parent.to_str() != Some(&parent_id().to_string()) => {
            return ExitCode::FAILURE;
        }
        // It comes back only if it fails.
        Ok(()) => Command::new(program).args(arguments).exec(),
        Err(error) => error.into(),
    };
    eprintln!("{}: {error}", program.to_string_lossy());
    ExitCode::FAILURE
}

/// The same port on both sides, as the service checks it in `Host`.
fn forwarded(port: u16) -> String {
    format!("127.0.0.1:{port}:127.0.0.1:{port}")
}

/// `ssh -G` leaves the two usual ways to write the home as they are.
fn in_home(path: &str) -> String {
    let rest = path.strip_prefix("~/").or(path.strip_prefix("%d/"));
    match (rest, std::env::var("HOME")) {
        (Some(rest), Ok(home)) => format!("{home}/{rest}"),
        _ => path.to_owned(),
    }
}

/// A small file. `None` if it cannot be read, as most of the usual ones are missing.
fn read(path: &Path) -> Option<String> {
    let about = std::fs::metadata(path).ok()?;
    let is_right = about.is_file() && about.len() < 100_000;
    is_right.then(|| std::fs::read_to_string(path).ok())?
}

/// For the log and the terminal. What another machine says comes through here, so
/// that it cannot write a line of its own, or something that looks like another.
pub fn clean(text: &str) -> String {
    let shown = |letter: char| match letter {
        ' '..='~' => letter,
        '\t' => ' ',
        _ => '?',
    };
    let line: String = text.trim_end().chars().take(300).map(shown).collect();
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each option, what a file says instead, and then what `ssh` has to say of it.
    /// Of some it says nothing if they are off.
    const AGAINST: [(&str, &str, Option<&str>); OPTIONS.len()] = [
        ("BatchMode", "no", Some("yes")),
        ("PreferredAuthentications", "password", Some("publickey")),
        ("PubkeyAuthentication", "no", Some("true")),
        ("IdentitiesOnly", "no", Some("yes")),
        ("StrictHostKeyChecking", "no", Some("true")),
        ("HostKeyAlgorithms", "ssh-ed25519", Some(CERTIFICATES)),
        ("NoHostAuthenticationForLocalhost", "yes", Some("no")),
        ("VerifyHostKeyDNS", "yes", Some("false")),
        ("KnownHostsCommand", "/usr/bin/true", None),
        ("ControlMaster", "auto", Some("false")),
        ("ControlPath", "/tmp/control", None),
        ("ControlPersist", "yes", Some("no")),
        ("ForkAfterAuthentication", "yes", Some("no")),
        ("ProxyCommand", "/usr/bin/true", None),
        ("ProxyJump", "other", None),
        ("SessionType", "none", Some("default")),
        ("RemoteCommand", "true", None),
        ("ExitOnForwardFailure", "no", Some("yes")),
        ("ForwardAgent", "yes", Some("no")),
        ("ForwardX11", "yes", Some("no")),
        ("Tunnel", "yes", Some("false")),
        ("UpdateHostKeys", "yes", Some("false")),
        ("AddKeysToAgent", "yes", Some("false")),
        ("PermitLocalCommand", "yes", Some("no")),
        ("ConnectTimeout", "1000", Some("10")),
        ("ConnectionAttempts", "9", Some("1")),
        ("ServerAliveInterval", "0", Some("10")),
        ("ServerAliveCountMax", "1000", Some("2")),
        ("LogLevel", "QUIET", Some("INFO")),
        ("VisualHostKey", "yes", Some("no")),
        ("CanonicalizeHostname", "yes", Some("false")),
    ];

    /// Only the beginning, as it is long.
    const CERTIFICATES: &str = "ssh-ed25519-cert-v01@openssh.com,";

    #[test]
    fn no_file_can_turn_off_an_option() {
        let program = Path::new("/usr/bin/ssh");
        if !program.exists() {
            assert!(std::env::var_os("CI").is_none(), "ssh is not installed");
            eprintln!("SKIPPED: ssh is not installed");
            return;
        }
        let folder = tempfile::tempdir().expect("a folder");
        for (name, other, wanted) in AGAINST {
            let config = folder.path().join(name);
            std::fs::write(&config, format!("{name} {other}\n")).expect("a file");
            let ssh = Ssh {
                program: program.into(),
                starter: PathBuf::new(),
                config: Some(config.clone()),
                account: "client".into(),
                machine: "machine".into(),
                port: 7391,
            };
            // What it says of this option.
            let says = |arguments: Vec<OsString>| {
                let output = Command::new(program).arg("-G").args(arguments).output();
                let output = output.expect("ssh starts");
                let output = String::from_utf8(output.stdout).expect("text");
                if output.is_empty() {
                    return Some("an error".into());
                }
                let start = format!("{} ", name.to_lowercase());
                let mut lines = output.lines();
                lines.find_map(|line| line.strip_prefix(&start).map(str::to_owned))
            };
            let is_right = |said: Option<String>| match (said, wanted) {
                (Some(said), Some(wanted)) if wanted == CERTIFICATES => said.starts_with(wanted),
                (said, wanted) => said.as_deref() == wanted,
            };
            assert!(is_right(says(ssh.arguments())), "{name}");
            // Else this would show nothing.
            let without = vec!["-F".into(), config.into(), "machine".into()];
            assert!(!is_right(says(without)), "{name} is not as the file says");
        }
    }

    #[test]
    fn what_is_shown_has_no_hidden_characters_and_an_end() {
        let text = "a\tb\u{1b}[2Jc\nd\u{202e}e\u{e9}\r\n";
        assert_eq!(clean(text), "a b?[2Jc?d?e?");
        assert_eq!(clean(&"x".repeat(1000)).len(), 300);
    }
}
