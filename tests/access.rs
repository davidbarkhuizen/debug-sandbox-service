//! `access`, which tells a client on another machine how to reach the service: by
//! itself, and as the one command of a real SSH server.

mod common;
#[path = "common/ssh.rs"]
mod ssh;

use std::fs::{self, Permissions};
use std::io::{BufRead, BufReader, Read, Write, pipe};
use std::net::Shutdown;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use common::{PATIENCE, folder, text};
use debug_sandbox_service::clients::{Announced, Place};
use debug_sandbox_service::http::Secret;
use debug_sandbox_service::remote::access::run;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use ssh::Server;
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_debug-sandbox-service");

/// So long that only what is noticed at once is noticed in a test.
const NEVER: Duration = Duration::from_secs(3600);

const OFTEN: Duration = Duration::from_millis(1);

/// The file as the service writes it.
struct Service {
    folder: TempDir,
    file: PathBuf,
}

impl Service {
    fn new() -> Service {
        let folder = folder();
        let file = folder
            .path()
            .join("tool-servers/debug-sandbox-service.json");
        Service { folder, file }
    }

    /// The file is there as long as what this returns, and has the secret.
    fn start(&self) -> (Announced, String) {
        let secret = Secret::new().expect("a secret");
        let place = Place::of_user(self.folder.path()).expect("a place");
        let announced = place.announce(7391, &secret).expect("announced");
        (announced, secret.reveal().to_owned())
    }

    /// Something else in its place, in one step.
    fn put(&self, content: &str) {
        let parent = self.file.parent().expect("a folder");
        fs::create_dir_all(parent).expect("a folder");
        let unfinished = parent.join("unfinished");
        fs::write(&unfinished, content).expect("a file");
        fs::rename(unfinished, &self.file).expect("in its place");
    }

    fn put_number(&self, number: u64) {
        let secret = number.to_string().repeat(50);
        self.put(&json!({ "address": "", "secret": secret, "number": number }).to_string());
    }
}

/// `access` on a thread, with a socket.
struct Here {
    client: UnixStream,
    lines: BufReader<UnixStream>,
    ended: Receiver<()>,
}

impl Here {
    fn start(file: &Path, every: Duration) -> Here {
        let (client, own) = UnixStream::pair().expect("sockets");
        Here::with(file, every, client, own)
    }

    fn with(file: &Path, every: Duration, client: UnixStream, own: UnixStream) -> Here {
        client.set_read_timeout(Some(PATIENCE)).expect("set");
        client.set_write_timeout(Some(PATIENCE)).expect("set");
        let (send, ended) = channel();
        let file = file.to_owned();
        thread::spawn(move || {
            run(&file, &own, every).expect("a good end");
            // So that the other end learns of it only after this.
            let _ = send.send(());
        });
        let lines = BufReader::new(client.try_clone().expect("a copy"));
        Here {
            client,
            lines,
            ended,
        }
    }

    #[track_caller]
    fn next(&mut self) -> Value {
        next(&mut self.lines)
    }

    #[track_caller]
    fn ends(&self) {
        self.ended.recv_timeout(PATIENCE).expect("it goes on");
    }

    fn goes_on(&self) -> bool {
        self.ended.try_recv().is_err()
    }
}

/// The next line, which has to be whole.
#[track_caller]
fn next(lines: &mut impl BufRead) -> Value {
    let mut line = String::new();
    lines.read_line(&mut line).expect("a line in time");
    assert!(line.ends_with('\n'), "no whole line: {line:?}");
    serde_json::from_str(&line).expect("JSON")
}

/// Reads on a thread, as waiting for a pipe has no limit of time. It closes the
/// pipe after the first line that nobody takes.
fn lines_of(pipe: impl Read + Send + 'static) -> Receiver<String> {
    let (send, lines) = channel();
    thread::spawn(move || {
        for line in BufReader::new(pipe).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    lines
}

#[track_caller]
fn from(lines: &Receiver<String>) -> Value {
    let line = lines.recv_timeout(PATIENCE).expect("a line in time");
    serde_json::from_str(&line).expect("JSON")
}

fn gone() -> Value {
    json!({ "service": null })
}

#[track_caller]
fn soon(what: &str, mut is_so: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < PATIENCE, "not soon: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn it_tells_when_the_service_comes_changes_and_goes() {
    let service = Service::new();
    let mut here = Here::start(&service.file, OFTEN);
    // Also the folder is missing.
    assert_eq!(here.next(), gone());
    let (first, secret) = service.start();
    let content = fs::read(&service.file).expect("the file");
    let content: Value = serde_json::from_slice(&content).expect("JSON");
    assert_eq!(content["secret"], secret.as_str());
    assert_eq!(here.next(), json!({ "service": content }));
    // Another one in its place, which the first then leaves alone.
    let (second, secret) = service.start();
    assert_eq!(here.next()["service"]["secret"], secret.as_str());
    drop(first);
    drop(second);
    assert_eq!(here.next(), gone());
    // As systemd does, with the folder.
    fs::remove_dir(service.file.parent().expect("a folder")).expect("deleted");
    let (_third, secret) = service.start();
    assert_eq!(here.next()["service"]["secret"], secret.as_str());
}

#[test]
fn no_line_is_half_a_file_or_older_than_the_one_before() {
    let service = Service::new();
    service.put_number(0);
    let mut here = Here::start(&service.file, Duration::ZERO);
    let last = 3000;
    thread::scope(|scope| {
        scope.spawn(|| (1..=last).for_each(|number| service.put_number(number)));
        let mut before = None;
        while before != Some(last) {
            let line = here.next();
            let number = line["service"]["number"].as_u64();
            assert!(number.is_some(), "{line}");
            assert!(number > before, "{number:?} after {before:?}");
            before = number;
        }
    });
}

#[test]
fn a_client_that_does_not_read_gets_only_the_newest() {
    let service = Service::new();
    service.put_number(0);
    let (mut client, mut own) = UnixStream::pair().expect("sockets");
    // No room is left.
    own.set_nonblocking(true).expect("set");
    let mut before = 0;
    while let Ok(written) = own.write(&[b'-'; 1000]) {
        before += written;
    }
    own.set_nonblocking(false).expect("set");
    let mut here = Here::with(
        &service.file,
        OFTEN,
        client.try_clone().expect("a copy"),
        own,
    );
    let last = 50;
    for number in 1..=last {
        service.put_number(number);
        // Long enough to be seen. If not, the test only shows less.
        thread::sleep(Duration::from_millis(5));
    }
    client.read_exact(&mut vec![0; before]).expect("the rest");
    let first = here.next()["service"]["number"].as_u64();
    // One that was there just before the last, or the last.
    assert!(first >= Some(last - 1), "{first:?} was kept");
    if first != Some(last) {
        assert_eq!(here.next()["service"]["number"], last);
    }
}

#[test]
fn it_ends_with_the_connection_while_nothing_changes() {
    let service = Service::new();
    // Before and after the client read a line.
    for read in [true, false] {
        let mut here = Here::start(&service.file, NEVER);
        if read {
            here.next();
        }
        here.client.shutdown(Shutdown::Both).expect("closed");
        here.ends();
    }
    // With pipes, as the SSH server has them. The input stays open.
    let mut access = Command::new(PROGRAM)
        .args(["access", "--file", text(&service.file)])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("it starts");
    let mut lines = BufReader::new(access.stdout.take().expect("a pipe"));
    assert_eq!(next(&mut lines), gone());
    drop(lines);
    soon("it ends", || {
        access.try_wait().expect("its state").is_some()
    });
    assert!(access.wait().expect("ended").success());
}

#[test]
fn a_line_that_was_begun_comes_to_its_end() {
    let service = Service::new();
    let long = |number| json!({ "address": "", "secret": "1".repeat(9_000), "number": number });
    service.put(&long(1).to_string());
    // Of the 64 KiB of a pipe, 4 are left. So the line stops in the middle.
    let (mut reader, mut writer) = pipe().expect("a pipe");
    writer.write_all(&[b'-'; 60 * 1024]).expect("written");
    let file = service.file.clone();
    thread::spawn(move || run(&file, writer, OFTEN));
    thread::sleep(Duration::from_millis(50));
    service.put(&long(2).to_string());
    // Long enough to be seen. If not, the test only shows less.
    thread::sleep(Duration::from_millis(50));
    reader.read_exact(&mut [0; 60 * 1024]).expect("the rest");
    let lines = lines_of(reader);
    assert_eq!(from(&lines)["service"], long(1));
    assert_eq!(from(&lines)["service"], long(2));
}

#[test]
fn nothing_that_arrives_changes_anything() {
    let service = Service::new();
    let mut here = Here::start(&service.file, OFTEN);
    assert_eq!(here.next(), gone());
    let sent = b"access --file /etc/passwd\n\x04\x03{\"service\":{}}\n";
    here.client.write_all(sent).expect("sent");
    // The end of the input is not the end of the connection.
    here.client.shutdown(Shutdown::Write).expect("closed");
    let (_announced, secret) = service.start();
    assert_eq!(here.next()["service"]["secret"], secret.as_str());
    assert!(here.goes_on());
    here.client.shutdown(Shutdown::Both).expect("closed");
    here.ends();
}

#[test]
fn what_no_service_writes_is_a_problem_without_its_content() {
    let service = Service::new();
    let (announced, secret) = service.start();
    let good = fs::read_to_string(&service.file).expect("the file");
    drop(announced);
    let problem = |what: &str| {
        let line = Here::start(&service.file, NEVER).next();
        assert_eq!(line["service"], Value::Null, "{what}: {line}");
        assert!(!line.to_string().contains(&secret), "{what}: {line}");
        let problem = line["problem"].as_str();
        problem
            .unwrap_or_else(|| panic!("{what}: {line}"))
            .to_owned()
    };
    let large = |size: usize| {
        let more = "x".repeat(size - good.len() - 10);
        good.replacen('{', &format!("{{\"more\":\"{more}\","), 1)
    };
    // The second one is not too large by itself, but its line would be.
    let (large, line) = (large(10_100), large(9_995));
    for content in [
        "",
        "[]",
        &good[..good.len() - 1],
        "{\"secret\":\"1\"}",
        &large,
        &line,
    ] {
        service.put(content);
        problem(content);
    }
    let other = service.folder.path().join("other");
    fs::write(&other, &good).expect("a file");
    fs::remove_file(&service.file).expect("deleted");
    symlink(&other, &service.file).expect("a link");
    problem("a link");
    fs::remove_file(&service.file).expect("deleted");
    fs::create_dir(&service.file).expect("a folder");
    problem("a folder");
    fs::remove_dir(&service.file).expect("deleted");
    // Nobody writes to it, and nobody waits for that.
    let status = Command::new("/usr/bin/mkfifo").arg(&service.file).status();
    assert!(status.expect("mkfifo starts").success());
    problem("a pipe");
    service.put(&good);
    fs::set_permissions(&service.file, Permissions::from_mode(0o000)).expect("set");
    assert!(problem("for others").contains("Permission denied"));
}

#[test]
fn other_arguments_are_refused_and_not_repeated() {
    for arguments in [
        &["access", "0123"][..],
        &["access", "--file"],
        &["access", "--file", "a", "0123"],
    ] {
        let output = Command::new(PROGRAM)
            .args(arguments)
            .output()
            .expect("it starts");
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("0123"));
    }
}

/// The processes that have this file as an argument: `access`, and the shell by
/// which the SSH server starts it.
fn running(file: &Path) -> Vec<String> {
    let processes = fs::read_dir("/proc").expect("/proc").flatten();
    let arguments = processes.filter_map(|process| fs::read(process.path().join("cmdline")).ok());
    arguments
        .map(|line| String::from_utf8_lossy(&line).replace('\0', " "))
        .filter(|line| line.contains(text(file)))
        .collect()
}

fn server(service: &Service) -> Option<Server> {
    Server::start(&format!("{PROGRAM} access --file {}", text(&service.file)))
}

/// `ssh`, which is killed with this. So none is left after a test that fails.
struct Client {
    process: Child,
    lines: Receiver<String>,
    input: Option<ChildStdin>,
}

impl Client {
    fn start(mut ssh: Command) -> Client {
        let mut process = ssh.spawn().expect("ssh starts");
        let lines = lines_of(process.stdout.take().expect("a pipe"));
        let input = process.stdin.take();
        Client {
            process,
            lines,
            input,
        }
    }

    #[track_caller]
    fn next(&self) -> Value {
        from(&self.lines)
    }

    /// Sends something, and then the end of the input.
    fn send(&mut self, bytes: &[u8]) {
        let mut input = self.input.take().expect("a pipe");
        input.write_all(bytes).expect("sent");
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

#[test]
fn by_ssh_a_client_has_the_new_secret_in_the_same_connection() {
    let service = Service::new();
    let Some(server) = server(&service) else {
        return;
    };
    let (first, old) = service.start();
    // What it asks for is not done.
    let asked = ["access", "--file", "/etc/passwd;", "echo", "asked"];
    let mut client = Client::start(server.client(&[], &asked));
    assert_eq!(client.next()["service"]["secret"], old.as_str());
    // The client goes on without an input.
    client.send(b"echo typed\n");
    drop(first);
    assert_eq!(client.next(), gone());
    let (_second, new) = service.start();
    assert_eq!(client.next()["service"]["secret"], new.as_str());
    let arguments = running(&service.file);
    assert!(!arguments.is_empty());
    assert!(arguments.iter().all(|line| !line.contains(&new)));
    assert!(!server.log().contains(&old) && !server.log().contains(&new));
    drop(client);
    soon("no access is left", || running(&service.file).is_empty());
}

#[test]
fn by_ssh_it_ends_with_a_client_that_is_silent() {
    let service = Service::new();
    let Some(server) = server(&service) else {
        return;
    };
    let client = Client::start(server.client(&[], &[]));
    assert_eq!(client.next(), gone());
    // As if the cable were pulled: no answer, and no end of the connection.
    kill_process(Pid::from_child(&client.process), Signal::STOP).expect("a signal");
    soon("no access is left", || running(&service.file).is_empty());
}

#[test]
fn by_ssh_it_ends_with_its_channel_while_the_connection_stays() {
    let service = Service::new();
    let Some(server) = server(&service) else {
        return;
    };
    let control = server.folder.path().join("control");
    let control = format!("ControlPath={}", text(&control));
    // This one has the connection, and the next one a channel in it.
    let master = ["-o", &control, "-o", "ControlMaster=yes"];
    let mut master = Client::start(server.client(&master, &[]));
    assert_eq!(master.next(), gone());
    let one = running(&service.file).len();
    let mut client = Client::start(server.client(&["-o", &control], &[]));
    assert_eq!(client.next(), gone());
    assert!(running(&service.file).len() > one);
    // More than pipes hold, and `access` reads nothing of it.
    client.send(&vec![b'-'; 1_500_000]);
    drop(client);
    soon("only one is left", || running(&service.file).len() == one);
    assert!(master.process.try_wait().expect("its state").is_none());
    drop(master);
    soon("no access is left", || running(&service.file).is_empty());
}
