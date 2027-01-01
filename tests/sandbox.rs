//! The sandbox, with the real programs of the system.

mod common;

use std::path::Path;
use std::process::{Command, Output};

/// Runs a program of `/usr/bin` by `bwrap`, without a network and apart from
/// all other processes.
fn in_sandbox(bwrap: &Path, command: &[&str]) -> Output {
    Command::new(bwrap)
        .args(["--unshare-all", "--unshare-user", "--disable-userns"])
        .args(["--die-with-parent", "--new-session"])
        .args(["--ro-bind", "/usr", "/usr"])
        .args(["--symlink", "usr/lib", "/lib"])
        .args(["--symlink", "usr/lib64", "/lib64"])
        .args(["--proc", "/proc", "--dev", "/dev"])
        .args(["--remount-ro", "/"])
        .args(command)
        .output()
        .expect("bwrap starts")
}

/// If this fails, the system refuses sandboxes, and no other test of them
/// means anything.
#[test]
fn bwrap_may_start_a_program() {
    let Some(bwrap) = common::program("bwrap") else {
        return;
    };
    let output = in_sandbox(&bwrap, &["/usr/bin/true"]);
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{}: {message}", output.status);
}

/// `true` says nothing, so this shows that a program really ran, and where.
#[test]
fn a_program_in_bwrap_has_a_network_of_its_own() {
    let Some(bwrap) = common::program("bwrap") else {
        return;
    };
    let outside = std::fs::read_link("/proc/self/ns/net").expect("the network of this test");
    let outside = outside.to_str().expect("text");

    let output = in_sandbox(&bwrap, &["/usr/bin/readlink", "/proc/self/ns/net"]);
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{}: {message}", output.status);
    let inside = String::from_utf8(output.stdout).expect("text");
    let inside = inside.trim_end();

    println!("network outside: {outside}, inside: {inside}");
    assert!(inside.starts_with("net:["), "{inside}");
    assert_ne!(inside, outside);
}
