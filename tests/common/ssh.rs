//! An SSH server of the test's own, on 127.0.0.1, with authorities and keys of its
//! own. It runs without rights of an administrator, and nothing of the user's own
//! configuration, keys or `ssh-agent` is used.
#![allow(dead_code, reason = "not all tests use all of it")]

use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, kill_process};
use tempfile::TempDir;

use crate::common::{PATIENCE, folder, program, text};

/// The configuration of the server is tried as the specification has it.
const SPECIFICATION: &str = include_str!("../../docs/spec.md");

/// The name by which the client knows the machine. Its certificate has it.
pub const MACHINE: &str = "sandbox-host";

/// The name in the certificate of the client.
const PRINCIPAL: &str = "sandbox-client";

pub struct Server {
    process: Child,
    pub port: u16,
    /// Without other rights, a server lets in only who started it.
    pub account: String,
    pub folder: TempDir,
}

impl Server {
    /// It runs `command` for each client, whatever that asks for. `None` if there
    /// is no SSH server here.
    pub fn start(command: &str) -> Option<Server> {
        Server::with(command, 7391)
    }

    /// `service` is the one port that clients may reach.
    pub fn with(command: &str, service: u16) -> Option<Server> {
        program("ssh")?;
        program("ssh-keygen")?;
        let sshd = Path::new("/usr/sbin/sshd");
        if !sshd.exists() {
            assert!(std::env::var_os("CI").is_none(), "sshd is not installed");
            eprintln!("SKIPPED: sshd is not installed");
            return None;
        }
        let folder = folder();
        let path = |name: &str| folder.path().join(name);
        for key in ["user_ca", "host_ca", "host", "client"] {
            let made = ["-q", "-t", "ed25519", "-N", "", "-C", key, "-f"];
            keygen(&made, &path(key));
        }
        sign(folder.path(), "user_ca", "client", &["-V", "+1d"]);
        let ca = path("host_ca");
        let certificate = ["-q", "-s", text(&ca), "-h", "-I", "test", "-n", MACHINE];
        keygen(&certificate, &path("host.pub"));
        write(&path("principals"), PRINCIPAL);
        write(&path("revoked"), "");
        let authority = fs::read_to_string(path("host_ca.pub")).expect("a key");
        let known = format!("@cert-authority {MACHINE} {authority}");
        write(&path("known_hosts"), &known);

        let id = Command::new("/usr/bin/id").arg("-un").output();
        let account = String::from_utf8(id.expect("id starts").stdout).expect("text");
        let account = account.trim_end().to_owned();
        let at = text(folder.path());
        let configuration = format!(
            "ListenAddress 127.0.0.1
HostKey {at}/host
# Only for a test: the folder above this one is for all, no account is changed, and
# many logins fail from the same address.
StrictModes no
UsePAM no
PerSourcePenalties no
PidFile none
{}",
            configuration(at, &account, command, service)
        );
        write(&path("sshd_config"), &configuration);
        let (process, port) = listening(sshd, &path("sshd_config"), &path("log"));
        Some(Server {
            process,
            port,
            account,
            folder,
        })
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(name)
    }

    /// A new pair of keys, or an authority.
    pub fn key(&self, name: &str, kind: &[&str]) {
        let made = [&["-q", "-N", "", "-C", name, "-t"][..], kind, &["-f"]].concat();
        keygen(&made, &self.path(name));
    }

    /// A certificate for a client, in the place of an older one. What comes last in
    /// `more` counts, as with the name of the account.
    pub fn sign(&self, authority: &str, key: &str, more: &[&str]) {
        sign(self.folder.path(), authority, key, more);
    }

    /// From now on, the machine shows only its key.
    pub fn without_certificate(&self) {
        let path = self.path("sshd_config");
        let all = fs::read_to_string(&path).expect("a file");
        let lines = all
            .lines()
            .filter(|line| !line.starts_with("HostCertificate"));
        write(&path, &lines.collect::<Vec<_>>().join("\n"));
        kill_process(Pid::from_child(&self.process), Signal::HUP).expect("a signal");
    }

    /// A file like `~/.ssh/config`, by which `ssh` finds this server as [`MACHINE`].
    /// What is in `first` counts before the rest.
    pub fn config(&self, key: &str, first: &str) -> PathBuf {
        let (at, port) = (text(self.folder.path()), self.port);
        let config = format!(
            "{first}
Host {MACHINE}
    HostName 127.0.0.1
    Port {port}
    HostKeyAlias {MACHINE}
    IdentityFile {at}/{key}
    IdentityAgent none
    UserKnownHostsFile {at}/known_hosts
    GlobalKnownHostsFile none
"
        );
        write(&self.path("ssh_config"), &config);
        self.path("ssh_config")
    }

    /// `ssh` as a client starts it. `options` come before the name of the machine,
    /// and `asked` is the command that it asks for.
    pub fn client(&self, options: &[&str], asked: &[&str]) -> Command {
        self.client_with("client", options, asked)
    }

    /// With this key, and its certificate if it has one.
    pub fn client_with(&self, key: &str, options: &[&str], asked: &[&str]) -> Command {
        let at = text(self.folder.path());
        let mut ssh = Command::new("/usr/bin/ssh");
        ssh.args(["-T", "-F", "none", "-p", &self.port.to_string()]);
        for option in [
            format!("IdentityFile={at}/{key}"),
            format!("UserKnownHostsFile={at}/known_hosts"),
            format!("HostKeyAlias={MACHINE}"),
            "GlobalKnownHostsFile=none".into(),
            "IdentitiesOnly=yes".into(),
            "IdentityAgent=none".into(),
            "StrictHostKeyChecking=yes".into(),
            "BatchMode=yes".into(),
        ] {
            ssh.args(["-o", &option]);
        }
        ssh.args(options).arg("127.0.0.1").args(asked);
        ssh.stdin(Stdio::piped()).stdout(Stdio::piped());
        ssh
    }

    pub fn log(&self) -> String {
        fs::read_to_string(self.folder.path().join("log")).expect("the log")
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        // Connections have processes of their own. They end with their clients.
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Starts it at a free port. Another program can take that first, so there are
/// several tries.
fn listening(sshd: &Path, configuration: &Path, log: &Path) -> (Child, u16) {
    for _ in 0..10 {
        let free = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = free.local_addr().expect("an address").port();
        drop(free);
        let mut process = Command::new(sshd)
            .args(["-D", "-f", text(configuration), "-E", text(log)])
            .args(["-p", &port.to_string()])
            .spawn()
            .expect("sshd starts");
        let start = Instant::now();
        while process.try_wait().expect("its state").is_none() {
            assert!(start.elapsed() < PATIENCE, "sshd does not listen");
            let said = fs::read_to_string(log).unwrap_or_default();
            if said.contains(&format!("listening on 127.0.0.1 port {port}"))
                && TcpStream::connect(("127.0.0.1", port)).is_ok()
            {
                return (process, port);
            }
            thread::sleep(Duration::from_millis(5));
        }
    }
    panic!("no sshd: {}", fs::read_to_string(log).unwrap_or_default());
}

/// The lines of the specification, with the places of the test. So they are tried as
/// they are there.
fn configuration(at: &str, account: &str, command: &str, service: u16) -> String {
    let start = SPECIFICATION.find("\nHostCertificate ").expect("lines");
    let (lines, _) = SPECIFICATION[start + 1..]
        .split_once("```")
        .expect("an end");
    let mut lines = lines.to_owned();
    for (from, to) in [
        (
            "/etc/ssh/ssh_host_ed25519_key-cert.pub",
            format!("{at}/host-cert.pub"),
        ),
        ("/etc/ssh/sandbox_user_ca.pub", format!("{at}/user_ca.pub")),
        ("/etc/ssh/sandbox_revoked", format!("{at}/revoked")),
        ("/etc/ssh/sandbox_principals", format!("{at}/principals")),
        ("User sandbox-client", format!("User {account}")),
        ("127.0.0.1:7391", format!("127.0.0.1:{service}")),
        // So that a test does not take long.
        ("ClientAliveInterval 15", "ClientAliveInterval 1".into()),
        (
            "/usr/local/bin/debug-sandbox-service access",
            command.into(),
        ),
    ] {
        assert_eq!(lines.matches(from).count(), 1, "{from}");
        lines = lines.replace(from, &to);
    }
    lines
}

fn sign(folder: &Path, authority: &str, key: &str, more: &[&str]) {
    let authority = folder.join(authority);
    let usual = ["-q", "-s", text(&authority), "-I", "test", "-n", PRINCIPAL];
    let limits = ["-O", "clear", "-O", "permit-port-forwarding"];
    let all = [&usual[..], &limits, more].concat();
    keygen(&all, &folder.join(format!("{key}.pub")));
}

fn keygen(arguments: &[&str], file: &Path) {
    let status = Command::new("/usr/bin/ssh-keygen")
        .args(arguments)
        .arg(file)
        .status();
    assert!(status.expect("ssh-keygen starts").success());
}

fn write(file: &PathBuf, content: &str) {
    fs::write(file, content).expect("a file");
}
