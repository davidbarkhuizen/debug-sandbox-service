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

use tempfile::TempDir;

use crate::common::{PATIENCE, folder, program, text};

/// The name by which the client knows the machine. Its certificate has it.
const MACHINE: &str = "sandbox-host";

/// The name in the certificate of the client.
const PRINCIPAL: &str = "sandbox-client";

pub struct Server {
    process: Child,
    pub port: u16,
    pub folder: TempDir,
}

impl Server {
    /// It runs `command` for each client, whatever that asks for. `None` if there
    /// is no SSH server here.
    pub fn start(command: &str) -> Option<Server> {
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
        let (ca, limits) = (path("user_ca"), ["-O", "clear", "-O"]);
        let certificate = ["-q", "-s", text(&ca), "-I", "test", "-n", PRINCIPAL];
        let limits = [&limits[..], &["permit-port-forwarding", "-V", "+1d"]].concat();
        keygen(&[&certificate[..], &limits].concat(), &path("client.pub"));
        let ca = path("host_ca");
        let certificate = ["-q", "-s", text(&ca), "-h", "-I", "test", "-n", MACHINE];
        keygen(&certificate, &path("host.pub"));
        write(&path("principals"), PRINCIPAL);
        write(&path("revoked"), "");
        let authority = fs::read_to_string(path("host_ca.pub")).expect("a key");
        let known = format!("@cert-authority {MACHINE} {authority}");
        write(&path("known_hosts"), &known);

        let at = text(folder.path());
        // As in docs/spec.md. The times of ClientAlive are short here, and the port
        // that may be reached is left to the tests of `connect`.
        let configuration = format!(
            "ListenAddress 127.0.0.1
HostKey {at}/host
HostCertificate {at}/host-cert.pub
TrustedUserCAKeys {at}/user_ca.pub
RevokedKeys {at}/revoked
AuthorizedPrincipalsFile {at}/principals
AuthenticationMethods publickey
AuthorizedKeysFile none
AllowTcpForwarding local
AllowStreamLocalForwarding no
AllowAgentForwarding no
X11Forwarding no
PermitTunnel no
PermitTTY no
ClientAliveInterval 1
ClientAliveCountMax 3
ForceCommand {command}
# Only for a test: the folder above this one is for all, and no account is changed.
StrictModes no
UsePAM no
PidFile none
"
        );
        write(&path("sshd_config"), &configuration);
        let (process, port) = listening(sshd, &path("sshd_config"), &path("log"));
        Some(Server {
            process,
            port,
            folder,
        })
    }

    /// `ssh` as a client starts it. `options` come before the name of the machine,
    /// and `asked` is the command that it asks for.
    pub fn client(&self, options: &[&str], asked: &[&str]) -> Command {
        let at = text(self.folder.path());
        let mut ssh = Command::new("/usr/bin/ssh");
        ssh.args(["-T", "-F", "none", "-p", &self.port.to_string()]);
        for option in [
            format!("IdentityFile={at}/client"),
            format!("CertificateFile={at}/client-cert.pub"),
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
