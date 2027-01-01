//! The programs of the system that the service uses, and its own.

mod common;

use std::process::Command;

/// The first line that each says of itself, so that the log of CI names the
/// versions.
#[test]
fn the_external_programs_are_there() {
    for name in [
        "as", "bwrap", "cc", "gdb", "ld", "nasm", "objdump", "readelf", "strace",
    ] {
        let Some(path) = common::program(name) else {
            continue;
        };
        let output = Command::new(&path)
            .arg("--version")
            .output()
            .expect("the program starts");
        assert!(output.status.success(), "{name}: {}", output.status);
        let text = String::from_utf8_lossy(&output.stdout);
        println!("{name}: {}", text.lines().next().unwrap_or_default());
    }
}

#[test]
fn the_service_says_its_version() {
    let output = service(&["--version"]);
    assert!(output.status.success());
    let expected = format!("debug-sandbox-service {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
}

#[test]
fn an_unknown_command_is_an_error() {
    for arguments in [
        &[][..],
        &["unknown"],
        &["serve", "more"],
        &["--version", "more"],
    ] {
        let output = service(arguments);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}");
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).starts_with("Usage:"));
    }
}

fn service(arguments: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_debug-sandbox-service"))
        .args(arguments)
        .output()
        .expect("the service starts")
}
