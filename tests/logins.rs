//! Who can log in by SSH, and what they can do then: with a real SSH server, which
//! has the configuration of `docs/spec.md`.

mod common;
#[path = "common/ssh.rs"]
mod ssh;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use common::PATIENCE;
use ssh::Server;

const COMMAND: &str = "echo allowed";

/// What `ssh` printed, if it ended well, or what it said otherwise.
#[track_caller]
fn run(mut ssh: Command) -> Result<String, String> {
    ssh.stdin(Stdio::null()).stderr(Stdio::piped());
    let mut process = ssh.spawn().expect("ssh starts");
    let start = Instant::now();
    let status = loop {
        if let Some(status) = process.try_wait().expect("its state") {
            break status;
        }
        if start.elapsed() > PATIENCE {
            let _ = process.kill();
            panic!("ssh does not end");
        }
        thread::sleep(Duration::from_millis(5));
    };
    let (mut output, mut errors) = (String::new(), String::new());
    let pipe = process.stdout.as_mut().expect("a pipe");
    pipe.read_to_string(&mut output).expect("text");
    let pipe = process.stderr.as_mut().expect("a pipe");
    pipe.read_to_string(&mut errors).expect("text");
    if status.success() {
        Ok(output)
    } else {
        Err(errors)
    }
}

#[track_caller]
fn is_let_in(server: &Server, key: &str) {
    let output = run(server.client_with(key, &[], &[]));
    assert_eq!(output.as_deref(), Ok("allowed\n"));
}

/// The server has to say this, so that nothing else was the reason.
#[track_caller]
fn is_refused(server: &Server, key: &str, options: &[&str], reason: &str) {
    let before = server.log().len();
    let said = run(server.client_with(key, options, &[])).expect_err("let in");
    // In brackets is what the server would take: no password.
    assert!(said.contains("Permission denied (publickey)."), "{said}");
    let log = server.log().split_off(before);
    assert!(log.contains(reason), "{reason}: {log}");
}

#[test]
fn only_a_certificate_of_the_authority_for_this_account_is_let_in() {
    let Some(server) = Server::start(COMMAND) else {
        return;
    };
    is_let_in(&server, "client");
    is_refused(
        &server,
        "client",
        &["-o", "PreferredAuthentications=password"],
        "",
    );

    server.key("plain", &["ed25519"]);
    is_refused(&server, "plain", &[], "");

    // The same key each time, so that only the certificate can be the reason.
    let signed = |authority: &str, more: &[&str]| server.sign(authority, "plain", more);
    signed("user_ca", &[]);
    is_let_in(&server, "plain");
    signed("user_ca", &["-V", "-2d:-1d"]);
    is_refused(&server, "plain", &[], "Certificate invalid: expired");
    signed("user_ca", &["-V", "+1d:+2d"]);
    is_refused(&server, "plain", &[], "Certificate invalid: not yet valid");
    signed("user_ca", &["-n", "another"]);
    is_refused(
        &server,
        "plain",
        &[],
        "does not contain an authorized principal",
    );
    server.key("other_ca", &["ed25519"]);
    signed("other_ca", &[]);
    is_refused(&server, "plain", &[], "");
    // One for a machine, by the authority for clients.
    signed("user_ca", &["-h"]);
    is_refused(&server, "plain", &[], "");

    signed("user_ca", &[]);
    is_let_in(&server, "plain");
    let key = std::fs::read(server.path("plain.pub")).expect("a key");
    std::fs::write(server.path("revoked"), key).expect("a file");
    is_refused(&server, "plain", &[], "revoked");
    is_let_in(&server, "client");
    std::fs::remove_file(server.path("revoked")).expect("deleted");
    is_refused(&server, "client", &[], "revoked");
}

#[test]
fn a_client_gets_no_shell_no_terminal_and_no_other_port() {
    let (service, other) = (answering(), answering());
    let Some(server) = Server::with(COMMAND, service) else {
        return;
    };
    for asked in [&["echo", "asked"][..], &["/bin/sh", "-c", "echo asked"]] {
        let output = run(server.client(&[], asked));
        assert_eq!(output.as_deref(), Ok("allowed\n"));
    }
    let output = run(server.client(&["-s"], &["sftp"]));
    assert_eq!(output.as_deref().unwrap_or("allowed\n"), "allowed\n");
    // Also if its certificate allows one.
    server.sign("user_ca", "client", &["-O", "permit-pty"]);
    let mut terminal = server.client(&["-tt"], &[]);
    terminal.stderr(Stdio::piped()).stdin(Stdio::null());
    let output = terminal.output().expect("ssh starts");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.contains("PTY allocation request failed"), "{said}");

    let to = |port: u16| format!("127.0.0.1:{port}");
    let output = run(server.client(&["-W", &to(service)], &[]));
    assert_eq!(output.as_deref(), Ok("here"));
    for place in [to(other), to(server.port), format!("localhost:{service}")] {
        let said = run(server.client(&["-W", &place], &[])).expect_err("let through");
        assert!(said.contains("administratively prohibited"), "{said}");
    }
    let back = format!("0:{}", to(service));
    let failing = ["-o", "ExitOnForwardFailure=yes", "-R", &back];
    let said = run(server.client(&failing, &[])).expect_err("let back");
    assert!(said.contains("remote port forwarding failed"), "{said}");
}

/// A port at which somebody says `here`.
fn answering() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    thread::spawn(move || {
        for client in listener.incoming() {
            let _ = client.expect("a connection").write_all(b"here");
        }
    });
    port
}
