//! The list of refused system calls: that it refuses, and that what ordinary
//! programs need goes on working.

mod common;

use std::fs;

use common::{PATIENCE, Place, Tried, outside, program};
use debug_sandbox_service::sandbox::{Ended, Outcome};

const SOCKET: &str = "41";
const SOCKETPAIR: &str = "53";

/// With zeros as arguments, none of these does anything outside, but each has
/// another answer than that it does not exist.
#[test]
fn refused_calls_do_not_exist() {
    let Some(place) = Place::new() else { return };
    for (number, name) in [
        ("321", "bpf"),
        ("298", "perf_event_open"),
        ("425", "io_uring_setup"),
        ("426", "io_uring_enter"),
        ("427", "io_uring_register"),
        ("323", "userfaultfd"),
        ("248", "add_key"),
        ("249", "request_key"),
        ("250", "keyctl"),
        ("438", "pidfd_getfd"),
        ("304", "open_by_handle_at"),
        ("300", "fanotify_init"),
        ("154", "modify_ldt"),
        ("103", "syslog"),
        ("175", "init_module"),
        ("313", "finit_module"),
        ("176", "delete_module"),
        ("246", "kexec_load"),
        ("320", "kexec_file_load"),
    ] {
        let call = ["call", number];
        assert_ne!(outside(&call).0, "error ENOSYS\n", "{name}");
        place.inside(&call).refused_with(&["ENOSYS"]);
    }
    // Also with arguments that work: the keys of the session.
    let keys = ["call", "250", "0", "-3", "1"];
    assert!(outside(&keys).found().is_some());
    place.inside(&keys).refused_with(&["ENOSYS"]);
}

#[test]
fn only_three_kinds_of_sockets_can_be_made() {
    let Some(place) = Place::new() else { return };
    let (stream, raw) = ("1", "3");
    for family in ["1", "2", "10"] {
        let socket = ["call", SOCKET, family, stream];
        assert!(place.inside(&socket).found().is_some(), "{family}");
    }
    // AF_NETLINK and AF_ALG can be made outside by anybody.
    for (family, kind) in [("16", raw), ("38", "5")] {
        let socket = ["call", SOCKET, family, kind];
        assert!(outside(&socket).found().is_some(), "{family}");
        place.inside(&socket).refused_with(&["EAFNOSUPPORT"]);
    }
    // AF_VSOCK, AF_PACKET and AF_BLUETOOTH. Not each machine has them.
    for family in ["40", "17", "31"] {
        for call in [SOCKET, SOCKETPAIR] {
            let socket = ["call", call, family, stream];
            place.inside(&socket).refused_with(&["EAFNOSUPPORT"]);
        }
    }
}

#[test]
fn the_limit_for_core_files_cannot_be_changed() {
    let Some(place) = Place::new() else { return };
    let changed = outside(&["core-limit"]).0;
    assert!(changed.starts_with("4 worked, ") && changed.ends_with(" to 0\n"));
    assert_eq!(place.inside(&["core-limit"]).0, "0 worked, 1 to 1\n");
}

#[test]
fn calls_by_another_way_end_with_an_explanation() {
    let Some(place) = Place::new() else { return };
    for way in ["int80", "x32"] {
        let outcome = place.run(&["other-way", way]);
        assert_eq!(Tried::new("other-way", &outcome.output).0, "", "{way}");
        assert_eq!(outcome.ended, Ended::Signal(31), "{way}");
        let text = outcome.ended.explanation().expect("an explanation");
        assert!(text.contains("use syscall"));

        // One that catches the signal goes on, without the call.
        let tried = place.inside(&["other-way-caught", way]);
        assert_eq!(tried.0, "caught 31\nwent on: 0\n", "{way}");
    }
    assert_eq!(Ended::Signal(11).explanation(), None);
    if std::env::var_os("CI").is_some() {
        // That the way is real. Not each kernel has it.
        assert_eq!(outside(&["other-way", "int80"]).0, "went on: 1\n");
    }
}

/// Runs a script in the sandbox, with files beside it.
fn script(place: &Place, program: &str, arguments: &[&str], files: &[(&str, &str)]) -> Outcome {
    for (name, content) in files {
        fs::write(place.work.path().join(name), content).expect("a file");
    }
    let order = place.order(program, arguments);
    let sandbox = place.spawner.start(order).expect("a sandbox");
    sandbox.run(b"", PATIENCE).expect("a result")
}

#[track_caller]
fn good(outcome: &Outcome) -> String {
    let output = String::from_utf8_lossy(&outcome.output).into_owned();
    let errors = String::from_utf8_lossy(&outcome.errors);
    assert_eq!(outcome.ended, Ended::Exit(0), "{output}\n{errors}");
    output
}

const LOOP: &str = "\
volatile int total;
int main(void) {
    for (int i = 1; i <= 3; i++) total += i;
    return total;
}
";

#[test]
fn a_debugger_works() {
    let Some(place) = Place::new() else { return };
    if program("gdb").is_none() {
        return;
    }
    let commands = "\
        set confirm off\nbreak main\nrun\nwatch total\ncontinue\ncontinue\n\
        print total\nstepi\ninfo registers rip\ndelete\ncontinue\n";
    let files = [("loop.c", LOOP), ("commands", commands)];
    let build = "cc -g -o /tmp/loop /work/loop.c && gdb -nx -batch -x /work/commands /tmp/loop";
    let output = good(&script(&place, "/bin/sh", &["-c", build], &files));
    for expected in [
        "Breakpoint 1, main",
        "Hardware watchpoint 2: total",
        "New value = 3",
        "$1 = 3",
        "exited with code 06",
    ] {
        assert!(output.contains(expected), "{expected}: {output}");
    }
}

#[test]
fn calls_can_be_watched() {
    let Some(place) = Place::new() else { return };
    if program("strace").is_none() {
        return;
    }
    let arguments = [
        "-f",
        "-o",
        "/dev/stdout",
        "/bin/sh",
        "-c",
        "/usr/bin/true; exit 0",
    ];
    let output = good(&script(&place, "/usr/bin/strace", &arguments, &[]));
    assert!(output.contains("execve(\"/usr/bin/true\""), "{output}");
    assert!(output.contains("exited with 0"), "{output}");
}

#[test]
fn assemblers_and_their_tools_work() {
    let Some(place) = Place::new() else { return };
    let gnu = ".globl _start\n_start: mov $7, %edi\nmov $60, %eax\nsyscall\n";
    let nasm = "global _start\n_start: mov edi, 7\nmov eax, 60\nsyscall\n";
    let files = [("gnu.s", gnu), ("nasm.asm", nasm)];
    let rest = "&& ld -o /tmp/a /tmp/a.o && objdump -d /tmp/a && { /tmp/a; test $? = 7; }";
    let mut ways = vec!["as -o /tmp/a.o /work/gnu.s"];
    if program("nasm").is_some() {
        ways.push("nasm -f elf64 -o /tmp/a.o /work/nasm.asm");
    }
    for way in ways {
        let line = format!("{way} {rest}");
        let output = good(&script(&place, "/bin/sh", &["-c", &line], &files));
        assert!(output.contains("syscall"), "{output}");
    }
}

/// With the standard library alone. Each part says that it is done.
#[test]
fn ordinary_python_works() {
    let Some(place) = Place::new() else { return };
    if program("python3").is_none() {
        return;
    }
    let source = include_str!("programs/ordinary.py");
    let arguments = ["-I", "/work/ordinary.py"];
    let output = good(&script(
        &place,
        "/usr/bin/python3",
        &arguments,
        &[("ordinary.py", source)],
    ));
    let done: Vec<_> = output.lines().collect();
    assert_eq!(
        done,
        [
            "threads",
            "subprocess",
            "processes by fork",
            "processes by spawn",
            "processes by forkserver",
            "shared memory",
            "sockets",
            "asyncio",
            "sqlite3",
            "memory maps",
            "core limit",
        ]
    );
}
