//! `connect`, which makes a service on another machine look like one here: with a
//! real SSH server on this one, and with a program in the place of `ssh`.
//!
//! Both ends are at the same 127.0.0.1 here. So nothing can come out of the port that
//! is passed on. `systemd/test.sh` tries that, with an address of its own.

mod common;
#[path = "common/ssh.rs"]
mod ssh;

use std::cell::RefCell;
use std::fs::{self, Permissions};
use std::io::{BufRead, BufReader};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

use common::{PATIENCE, program, text};
use debug_sandbox_service::clients::{Announced, Place};
use debug_sandbox_service::clock::Clock;
use debug_sandbox_service::http::Secret;
use debug_sandbox_service::remote::connect::{Connect, Ssh};
use debug_sandbox_service::stop::Stop;
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use ssh::{MACHINE, Server};
use tempfile::TempDir;

const PROGRAM: &str = env!("CARGO_BIN_EXE_debug-sandbox-service");

/// A program in the place of `ssh`.
const OTHER_SSH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs/ssh.sh");

const OFTEN: Duration = Duration::from_millis(5);

/// A port for a test alone. Linux gives higher ones to programs that do not choose.
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(21_000);
    loop {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        // Not by opening it: a process that another test just starts could have a
        // copy of that for a moment.
        if TcpStream::connect(("127.0.0.1", port)).is_err() {
            return port;
        }
    }
}

fn is_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

#[track_caller]
fn soon(what: &str, mut is_so: impl FnMut() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < PATIENCE, "not soon: {what}");
        thread::sleep(OFTEN);
    }
}

/// Two runtime folders, as two machines have them: of the service, and of the client.
struct Two {
    there: TempDir,
    here: TempDir,
    port: u16,
}

impl Two {
    fn new() -> Two {
        let folder = common::folder;
        Two {
            there: folder(),
            here: folder(),
            port: free_port(),
        }
    }

    fn file(folder: &TempDir) -> PathBuf {
        let name = "tool-servers/debug-sandbox-service.json";
        folder.path().join(name)
    }

    /// The service is there as long as what this returns, and has this secret.
    fn serve(&self) -> (Announced, String) {
        let secret = Secret::new().expect("a secret");
        let place = Place::of_user(self.there.path()).expect("a place");
        let announced = place.announce(self.port, &secret).expect("announced");
        (announced, secret.reveal().to_owned())
    }

    fn server(&self) -> Option<Server> {
        let file = Two::file(&self.there);
        let command = format!("{PROGRAM} access --file {}", text(&file));
        Server::with(&command, self.port)
    }

    /// What clients here find.
    fn found(&self) -> Option<Value> {
        let content = fs::read(Two::file(&self.here)).ok()?;
        Some(serde_json::from_slice(&content).expect("a whole file"))
    }

    #[track_caller]
    fn finds(&self, secret: &str) {
        soon("the secret is here", || {
            self.found().is_some_and(|found| found["secret"] == secret)
        });
    }

    #[track_caller]
    fn finds_nothing(&self) {
        soon("the file goes", || self.found().is_none());
    }

    /// All names in the folder for clients.
    fn names(&self) -> Vec<String> {
        let folder = fs::read_dir(self.here.path().join("tool-servers"));
        let names = folder.expect("a folder").flatten();
        names
            .map(|entry| entry.file_name().into_string().expect("text"))
            .collect()
    }

    /// The program, as a user starts it.
    fn start(&self, server: &Server, config: &Path) -> Started {
        let mut command = Command::new(PROGRAM);
        command
            .args(["connect", "--port", &self.port.to_string()])
            .args(["--account", &server.account])
            .args(["--config", text(config), MACHINE])
            .env("XDG_RUNTIME_DIR", self.here.path());
        Started::new(command)
    }

    /// The same on a thread, with a clock that tests can move.
    fn run(&self, program: &str, account: &str, config: &Path) -> Here {
        let (send, said) = channel();
        let (stop, clock) = (Arc::new(Stop::new().expect("a stop")), Clock::default());
        let (asked, moved) = (stop.clone(), clock.clone());
        let ssh = Ssh {
            program: program.into(),
            starter: PROGRAM.into(),
            config: Some(config.into()),
            account: account.into(),
            machine: MACHINE.into(),
            port: self.port,
        };
        let runtime = self.here.path().to_owned();
        let thread = thread::spawn(move || {
            let connect = Connect {
                ssh,
                runtime,
                every: OFTEN,
                clock: moved,
                say: &|text| {
                    let _ = send.send(text.to_owned());
                },
            };
            connect.run(&asked).expect("a good end");
        });
        Here {
            said: Said::new(said),
            clock,
            stop,
            thread: Some(thread),
        }
    }
}

/// What the user is told.
struct Said {
    lines: Receiver<String>,
    all: RefCell<Vec<String>>,
}

impl Said {
    fn new(lines: Receiver<String>) -> Said {
        let all = RefCell::default();
        Said { lines, all }
    }

    /// Waits for a text with this in it. What comes before it is passed over.
    #[track_caller]
    fn until(&self, part: &str) -> String {
        loop {
            let Ok(text) = self.lines.recv_timeout(PATIENCE) else {
                panic!("nobody said {part:?}, but {:#?}", self.all.borrow());
            };
            self.all.borrow_mut().push(text.clone());
            if text.contains(part) {
                return text;
            }
        }
    }

    /// All that was said so far.
    fn all(&self) -> String {
        self.all.borrow_mut().extend(self.lines.try_iter());
        self.all.borrow().join("\n")
    }
}

struct Here {
    said: Said,
    clock: Clock,
    stop: Arc<Stop>,
    thread: Option<thread::JoinHandle<()>>,
}

impl Here {
    fn end(&mut self) {
        self.stop.ask();
        if let Some(thread) = self.thread.take() {
            thread.join().expect("ended well");
        }
    }
}

impl Drop for Here {
    fn drop(&mut self) {
        self.stop.ask();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Killed with this.
struct Started {
    process: Child,
    said: Said,
}

impl Started {
    fn new(mut command: Command) -> Started {
        let command = command.stdin(Stdio::null()).stderr(Stdio::piped());
        let mut process = command.spawn().expect("it starts");
        let (send, lines) = channel();
        let errors = BufReader::new(process.stderr.take().expect("a pipe"));
        thread::spawn(move || {
            for line in errors.lines().map_while(Result::ok) {
                let _ = send.send(line);
            }
        });
        Started {
            process,
            said: Said::new(lines),
        }
    }

    fn signal(&self, signal: Signal) {
        kill_process(Pid::from_child(&self.process), signal).expect("a signal");
    }

    /// How it ends, in time.
    #[track_caller]
    fn ends(&mut self) -> Option<i32> {
        soon("it ends", || {
            self.process.try_wait().expect("its state").is_some()
        });
        self.process.wait().expect("ended").code()
    }
}

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// The processes of `ssh` with this configuration, without `connect` itself.
fn running(config: &Path) -> Vec<Pid> {
    let processes = fs::read_dir("/proc").expect("/proc").flatten();
    let numbers = processes.filter_map(|entry| entry.file_name().to_str()?.parse().ok());
    numbers
        .filter(|number: &i32| {
            let line = fs::read(format!("/proc/{number}/cmdline")).unwrap_or_default();
            let line = String::from_utf8_lossy(&line).replace('\0', " ");
            line.contains(text(config)) && !line.contains(" connect ")
        })
        .filter_map(Pid::from_raw)
        .collect()
}

#[track_caller]
fn only(processes: &[Pid]) -> Pid {
    assert_eq!(processes.len(), 1, "{processes:?}");
    processes[0]
}

#[test]
fn clients_here_find_the_service_as_long_as_it_can_be_reached() {
    let two = Two::new();
    let Some(server) = two.server() else {
        return;
    };
    let config = server.config("client", "");
    let (first, old) = two.serve();
    let mut connect = two.start(&server, &config);
    two.finds(&old);
    let address = format!("http://127.0.0.1:{}", two.port);
    let all = json!({ "interface": 1, "name": "debug-sandbox-service", "address": address,
        "secret": old, "machine": MACHINE });
    assert_eq!(two.found(), Some(all));
    let about = fs::metadata(Two::file(&two.here)).expect("the file");
    assert_eq!(about.permissions().mode() & 0o7777, 0o600);
    assert!(!is_free(two.port));
    let ssh = only(&running(&config));

    // Anew, and away for a while, in the same connection.
    drop(first);
    let (second, new) = two.serve();
    two.finds(&new);
    drop(second);
    two.finds_nothing();
    connect.said.until("the service does not run on");
    let (_third, last) = two.serve();
    two.finds(&last);
    assert_eq!(only(&running(&config)), ssh);

    for process in [ssh, Pid::from_child(&connect.process)] {
        for file in ["cmdline", "environ"] {
            let path = format!("/proc/{}/{file}", process.as_raw_nonzero());
            let content = fs::read(path).expect("its own");
            let content = String::from_utf8_lossy(&content);
            assert!(!content.contains(&last), "{file}");
        }
    }
    connect.signal(Signal::TERM);
    assert_eq!(connect.ends(), Some(0));
    assert!(running(&config).is_empty() && is_free(two.port));
    assert_eq!(two.names(), [".debug-sandbox-service.connect-lock"]);
    let said = connect.said.all();
    for secret in [old, new, last] {
        assert!(!said.contains(&secret) && !server.log().contains(&secret));
    }
}

#[test]
fn a_killed_one_leaves_no_ssh_and_the_next_one_deletes_its_file() {
    let two = Two::new();
    let Some(server) = two.server() else {
        return;
    };
    let config = server.config("client", "");
    let (service, secret) = two.serve();
    let mut connect = two.start(&server, &config);
    two.finds(&secret);
    // There is only one at a time, and a second one changes nothing.
    let mut second = two.start(&server, &config);
    second.said.until("another connect is running");
    assert_eq!(second.ends(), Some(1));
    two.finds(&secret);
    connect.signal(Signal::KILL);
    connect.ends();
    soon("no ssh is left", || running(&config).is_empty());
    assert!(two.found().is_some());
    drop(service);
    let mut next = two.start(&server, &config);
    next.said.until("the service does not run on");
    assert_eq!(two.found(), None);
    // As when its terminal is closed.
    next.signal(Signal::HUP);
    assert_eq!(next.ends(), Some(0));
}

#[test]
fn a_connection_that_breaks_is_made_again() {
    let two = Two::new();
    let Some(server) = two.server() else {
        return;
    };
    let config = server.config("client", "");
    let (_service, secret) = two.serve();
    let mut here = two.run("/usr/bin/ssh", &server.account, &config);
    here.said.until("can be used");
    two.finds(&secret);
    for pause in [1, 2] {
        let ssh = only(&running(&config));
        kill_process(ssh, Signal::KILL).expect("a signal");
        here.said.until(&format!("Trying again in {pause} s"));
        assert_eq!(two.found(), None);
        here.clock.move_on(Duration::from_secs(pause));
        here.said.until("connected to");
        two.finds(&secret);
    }
    here.end();
    assert!(two.found().is_none() && running(&config).is_empty());
}

#[test]
fn a_file_of_another_program_stays_and_ours_comes_after_it() {
    let two = Two::new();
    let Some(server) = two.server() else {
        return;
    };
    let config = server.config("client", "");
    let (_service, secret) = two.serve();
    let own = Secret::new().expect("a secret");
    let place = || Place::of_user(two.here.path()).expect("a place");
    let first = place().announce(7391, &own).expect("announced");
    let here = two.run("/usr/bin/ssh", &server.account, &config);
    here.said.until("so that one stays");
    assert_eq!(two.found().expect("a file")["secret"], own.reveal());
    drop(first);
    two.finds(&secret);
    // One that comes later replaces ours, and then deletes its own.
    let second = place().announce(7391, &own).expect("announced");
    here.said.until("so that one stays");
    assert_eq!(two.found().expect("a file")["secret"], own.reveal());
    drop(second);
    two.finds(&secret);
}

#[test]
fn the_end_of_the_certificate_is_told() {
    let two = Two::new();
    let Some(server) = two.server() else {
        return;
    };
    let _service = two.serve();
    let config = server.config("client", "");
    server.sign("user_ca", "client", &["-V", "-1d:+31d"]);
    let mut here = two.run("/usr/bin/ssh", &server.account, &config);
    here.said.until("can be used");
    let said = here.said.all();
    assert!(!said.contains("certificate"), "{said}");
    // While the connection holds.
    here.clock.move_on(Duration::from_secs(36 * 60 * 60));
    here.said.until("client-cert.pub ends in 29 days");
    here.end();

    server.sign("user_ca", "client", &["-V", "-3d:-36h"]);
    let here = two.run("/usr/bin/ssh", &server.account, &config);
    here.said
        .until("client-cert.pub is over. It ended 1 day ago");
    here.said.until("Permission denied (publickey)");
    here.said.until("Trying again in 1 s");
    // A new one counts at the next try.
    server.sign("user_ca", "client", &[]);
    here.clock.move_on(Duration::from_secs(1));
    here.said.until("connected to");
}

#[test]
fn a_machine_has_to_show_its_certificate() {
    let two = Two::new();
    let Some(server) = two.server() else {
        return;
    };
    let _service = two.serve();
    let config = server.config("client", "");
    let refused = |reason: &str| {
        let here = two.run("/usr/bin/ssh", &server.account, &config);
        here.said.until("Trying again in 1 s");
        let said = here.said.all();
        assert!(said.contains(reason), "{reason}: {said}");
        assert_eq!(two.found(), None);
    };
    let known = fs::read_to_string(server.path("known_hosts")).expect("a file");
    let knows = |lines: &str| fs::write(server.path("known_hosts"), lines).expect("a file");
    let unknown = "known_hosts has no authority that has signed for a machine of this name";
    knows("");
    refused(unknown);
    knows(&known.replace(MACHINE, "another"));
    refused(unknown);
    server.key("other_ca", &["ed25519"]);
    let other = fs::read_to_string(server.path("other_ca.pub")).expect("a key");
    knows(&format!("@cert-authority {MACHINE} {other}"));
    refused(unknown);
    // Its key alone is not enough, also if the user knows it.
    let key = fs::read_to_string(server.path("host.pub")).expect("a key");
    knows(&format!("{MACHINE} {key}"));
    refused(unknown);
    // The right authority, and the name of another machine.
    knows(&known.replace(MACHINE, "*"));
    server.config("client", "HostKeyAlias another");
    refused("name is not a listed principal");
    server.config("client", "");
    knows(&format!("{known}\n{MACHINE} {key}"));
    server.without_certificate();
    refused("the machine has no certificate");
}

#[test]
fn the_configuration_of_the_user_cannot_make_another_kind_of_connection() {
    let two = Two::new();
    let Some(server) = two.server() else {
        return;
    };
    let (_service, secret) = two.serve();
    let trace = server.path("trace");
    let touch = format!("/usr/bin/touch {}", text(&trace));
    let control = server.path("control");
    let config = server.config(
        "client",
        &format!(
            "User nobody
ForkAfterAuthentication yes
ControlMaster auto
ControlPath {}
ControlPersist yes
SessionType none
RemoteCommand echo other
RequestTTY force
ProxyCommand {touch}
PermitLocalCommand yes
LocalCommand {touch}
KnownHostsCommand {touch}
StrictHostKeyChecking no
ForwardAgent yes
LogLevel QUIET
",
            text(&control)
        ),
    );
    let mut here = two.run("/usr/bin/ssh", &server.account, &config);
    two.finds(&secret);
    only(&running(&config));
    here.end();
    assert!(running(&config).is_empty() && !trace.exists() && !control.exists());

    for more in [
        "LocalForward 127.0.0.1:1 127.0.0.1:1",
        "RemoteForward 1 127.0.0.1:1",
        "DynamicForward 1",
    ] {
        server.config("client", more);
        let here = two.run("/usr/bin/ssh", &server.account, &config);
        here.said.until("forwards more ports");
    }
    server.config("client", "Nonsense yes");
    let here = two.run("/usr/bin/ssh", &server.account, &config);
    here.said.until("Bad configuration option: nonsense");
}

#[test]
fn a_key_with_a_passphrase_needs_an_agent_and_is_not_asked_for() {
    let two = Two::new();
    let Some(server) = two.server() else {
        return;
    };
    if program("ssh-agent").is_none() || program("ssh-add").is_none() {
        return;
    }
    let (_service, secret) = two.serve();
    let socket = server.path("agent");
    let mut agent = Command::new("/usr/bin/ssh-agent");
    agent
        .args(["-D", "-a", text(&socket)])
        .stdout(Stdio::null());
    let _agent = Started::new(agent);
    soon("the agent is there", || socket.exists());
    // It gets the key before that has a passphrase, so that nobody is asked here.
    let run = |command: &mut Command| {
        let output = command.output().expect("it starts");
        assert!(output.status.success(), "{output:?}");
    };
    let key = server.path("client");
    let mut add = Command::new("/usr/bin/ssh-add");
    run(add.arg(&key).env("SSH_AUTH_SOCK", &socket));
    let mut lock = Command::new("/usr/bin/ssh-keygen");
    run(lock.args(["-q", "-p", "-P", "", "-N", "passphrase", "-f", text(&key)]));

    let config = server.config("client", "");
    let here = two.run("/usr/bin/ssh", &server.account, &config);
    here.said.until("Permission denied (publickey)");
    here.said.until("has to be in ssh-agent");
    drop(here);
    let config = server.config("client", &format!("IdentityAgent {}", text(&socket)));
    let _here = two.run("/usr/bin/ssh", &server.account, &config);
    two.finds(&secret);
}

/// A folder for `tests/programs/ssh.sh`.
struct Other {
    folder: TempDir,
    config: PathBuf,
}

impl Other {
    fn new(lines: &[u8], errors: &str, holds: bool) -> Other {
        let folder = common::folder();
        let config = folder.path().join("config");
        let other = Other { folder, config };
        other.write(
            "configuration",
            b"localforward [127.0.0.1]:1 [127.0.0.1]:1\n",
        );
        other.write("lines", lines);
        other.write("errors", errors.as_bytes());
        other.write("started", b"");
        if holds {
            other.write("holds", b"");
        }
        other
    }

    fn write(&self, name: &str, content: &[u8]) {
        fs::write(self.folder.path().join(name), content).expect("a file");
    }

    /// How often it was started to connect.
    fn starts(&self) -> usize {
        let started = fs::read_to_string(self.folder.path().join("started"));
        started.expect("a file").lines().count()
    }
}

#[test]
fn it_waits_longer_after_each_failure_and_says_it_once() {
    let two = Two::new();
    let ssh = Other::new(b"", "no way there\n", false);
    let here = two.run(OTHER_SSH, "client", &ssh.config);
    here.said.until("ssh: no way there");
    for (tries, pause) in [1, 2, 4, 8, 16, 32, 60].into_iter().enumerate() {
        let said = here.said.until("Trying again");
        assert!(said.contains("ssh ended with 255"), "{said}");
        let all = here.said.all();
        assert!(said.ends_with(&format!(" in {pause} s")), "{all}");
        assert_eq!(ssh.starts(), tries + 1);
        // Until some time before it, as the real time goes on as well.
        let early = if pause >= 32 { 20 } else { 0 };
        if early > 0 {
            here.clock.move_on(Duration::from_secs(pause - early));
            thread::sleep(OFTEN * 4);
            assert_eq!(ssh.starts(), tries + 1, "too early");
        }
        let rest = if early > 0 { early } else { pause };
        here.clock.move_on(Duration::from_secs(rest));
        soon("the next try", || ssh.starts() == tries + 2);
    }
    assert_eq!(here.said.all().matches("no way there").count(), 1);
}

#[test]
fn nobody_waits_for_a_server_that_says_nothing() {
    let two = Two::new();
    let ssh = Other::new(b"{\"service\":", "", true);
    let mut here = two.run(OTHER_SSH, "client", &ssh.config);
    soon("it starts", || ssh.starts() == 1);
    here.clock.move_on(Duration::from_secs(30));
    here.said.until("no answer within 30 seconds");
    assert!(running(&ssh.config).is_empty());
    here.clock.move_on(Duration::from_secs(1));
    soon("the next try", || ssh.starts() == 2);
    here.end();
    assert!(running(&ssh.config).is_empty());
}

#[test]
fn what_no_service_sends_ends_the_connection() {
    let secret = "0123456789abcdef".repeat(4);
    let two = Two::new();
    let good = json!({ "service": { "interface": 1, "name": "debug-sandbox-service",
        "address": format!("http://127.0.0.1:{}", two.port), "secret": secret } });
    let good = format!("{good}\n");
    let other = format!("127.0.0.1:{}", two.port + 1);
    let here = format!("127.0.0.1:{}", two.port);
    for wrong in [
        good.replace(&here, &other),
        good.replace(&secret, "<script>"),
        "Welcome to this machine\n".into(),
        "x".repeat(10_001),
        "\n".into(),
    ] {
        // Also after a good one.
        for lines in [wrong.clone(), format!("{good}{wrong}")] {
            let ssh = Other::new(lines.as_bytes(), "", true);
            let here = two.run(OTHER_SSH, "client", &ssh.config);
            let said = here.said.until("sent something wrong");
            assert!(said.contains("Trying again in 1 s"), "{said}");
            assert_eq!(two.found(), None);
            assert!(running(&ssh.config).is_empty());
            let all = here.said.all();
            for part in ["script", "Welcome", "xxx", &secret, &other] {
                assert!(!all.contains(part), "{all}");
            }
        }
    }
    let ssh = Other::new(good.as_bytes(), "", true);
    let _here = two.run(OTHER_SSH, "client", &ssh.config);
    two.finds(&secret);
}

#[test]
fn a_text_from_the_other_machine_is_cleaned() {
    let two = Two::new();
    let long = format!("a\u{1b}]0;b\nc\u{202e}{}", "d".repeat(5000));
    let line = json!({ "service": null, "problem": long });
    let ssh = Other::new(
        format!("{line}\n").as_bytes(),
        "e\u{1b}[2Jf\r\n\u{7}\n",
        false,
    );
    let here = two.run(OTHER_SSH, "client", &ssh.config);
    let said = here.said.until("says: ");
    assert!(
        said.contains("says: a?]0;b?c?ddd") && said.len() < 400,
        "{said}"
    );
    assert_eq!(here.said.until("ssh: "), "ssh: e?[2Jf\nssh: ?");
}

#[test]
fn a_port_in_use_is_told_before_anybody_logs_in() {
    let two = Two::new();
    let taken = TcpListener::bind(("127.0.0.1", two.port)).expect("the port");
    let ssh = Other::new(b"{\"service\":null}\n", "", true);
    let here = two.run(OTHER_SSH, "client", &ssh.config);
    let said = here.said.until("no connection");
    let what = format!("port {} of this computer cannot be used", two.port);
    assert!(said.contains(&what), "{said}");
    assert_eq!(ssh.starts(), 0);
    drop(taken);
    here.clock.move_on(Duration::from_secs(1));
    here.said.until("connected to");
}

/// As `ssh-keygen` makes them, of each kind that needs no hardware.
#[test]
fn certificates_of_all_kinds_are_read() {
    let two = Two::new();
    let Some(server) = two.server() else {
        return;
    };
    for (name, kind) in [
        ("one", &["ed25519"][..]),
        ("two", &["rsa", "-b", "3072"]),
        ("three", &["ecdsa", "-b", "256"]),
        ("four", &["ecdsa", "-b", "384"]),
        ("five", &["ecdsa", "-b", "521"]),
    ] {
        server.key(name, kind);
        server.sign(
            "user_ca",
            name,
            &["-V", "-1d:+60h", "-n", "another,sandbox-client"],
        );
        let ssh = Other::new(b"", "", true);
        let key = server.path(name);
        for line in [
            format!("identityfile {}", text(&key)),
            format!("certificatefile {}-cert.pub", text(&key)),
        ] {
            let all = format!("localforward 1 1\nidentityfile ~/none\n{line}\n");
            ssh.write("configuration", all.as_bytes());
            let here = two.run(OTHER_SSH, "client", &ssh.config);
            here.said.until(&format!("{name}-cert.pub ends in 2 days"));
        }
    }
}

#[test]
fn wrong_arguments_start_nothing() {
    for arguments in [
        &["connect"][..],
        &["connect", "-oProxyCommand=x"],
        &["connect", "a b"],
        &["connect", "client@machine"],
        &["connect", ".."],
        &["connect", "--port", "machine"],
        &["connect", "--port", "22", "machine"],
        &["connect", "--port", "65536", "machine"],
        &["connect", "--account", "-v", "machine"],
        &["connect", "--other", "a", "machine"],
        &["connect", "machine", "another"],
    ] {
        let output = Command::new(PROGRAM)
            .args(arguments)
            .env_remove("XDG_RUNTIME_DIR")
            .output()
            .expect("it starts");
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
    }
    let folder = common::folder();
    fs::create_dir(folder.path().join("tool-servers")).expect("a folder");
    let open = Permissions::from_mode(0o755);
    fs::set_permissions(folder.path().join("tool-servers"), open).expect("set");
    let mut command = Command::new(PROGRAM);
    command.args(["connect", "machine"]);
    let mut connect = Started::new({
        command.env("XDG_RUNTIME_DIR", folder.path());
        command
    });
    connect.said.until("a folder of yours, with mode 700");
    assert_eq!(connect.ends(), Some(1));
}
