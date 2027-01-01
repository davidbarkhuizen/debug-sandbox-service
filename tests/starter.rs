//! The starter, and what it reports: an ordinary program, one that does not
//! start, and a hostile one that wants another report.

mod common;

use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixDatagram;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{PATIENCE, Place, Tried, hostile, outside};
use debug_sandbox_service::sandbox::{Ended, Error, KEPT, Outcome, Reason};

const SIGKILL: &str = "9";
const SIGTERM: &str = "15";
const SIGSTOP: &str = "19";

#[test]
fn a_crash_and_an_exit_code_are_told_apart() {
    let Some(place) = Place::new() else { return };
    for code in [0, 1, 7, 139, 255] {
        let outcome = place.run(&["exit", &code.to_string()]);
        assert_eq!(outcome.ended, Ended::Exit(code));
    }
    // 15 leaves no memory behind, so it starts no handler.
    let outcome = place.run(&["kill-and-stay", "0", SIGTERM]);
    assert_eq!(outcome.ended, Ended::Signal(15), "to its own group");

    // The limit of the starter keeps the handler of this machine away: see
    // `a_crash_starts_no_handler`.
    let outcome = place.run(&["crash"]);
    Tried::new("crash", &outcome.output);
    assert_eq!(outcome.ended, Ended::Signal(11));
}

#[test]
fn a_program_that_does_not_start_says_why() {
    let Some(place) = Place::new() else { return };
    let write = |name: &str, content: &[u8], mode| {
        let path = place.work.path().join(name);
        std::fs::write(&path, content).expect("a file");
        std::fs::set_permissions(&path, PermissionsExt::from_mode(mode)).expect("a mode");
    };
    let program = std::fs::read(hostile()).expect("the program");
    write("not-executable", &program, 0o644);
    write("text", b"just text\n", 0o755);
    write("empty", b"", 0o755);
    write("cut-off", &program[..100], 0o755);
    write("no-loader", b"#!/nonexistent/loader\n", 0o755);
    write("other-machine", &for_another_processor(&program), 0o755);
    write("good", &program, 0o755);

    for (name, reason) in [
        ("missing", Reason::NotFound),
        ("good/below", Reason::NotFound),
        ("no-loader", Reason::NotFound),
        ("not-executable", Reason::NotExecutable),
        (".", Reason::NotExecutable),
        ("text", Reason::WrongFormat),
        ("empty", Reason::WrongFormat),
        ("cut-off", Reason::WrongFormat),
        ("other-machine", Reason::WrongFormat),
    ] {
        let outcome = place.run_program(&format!("/work/{name}"), &[]);
        assert_eq!(outcome.ended, Ended::NotStarted(reason), "{name}");
        assert!(outcome.output.is_empty() && outcome.errors.is_empty());
    }
    let outcome = place.run_program("/work/good", &["exit", "0"]);
    assert_eq!(outcome.ended, Ended::Exit(0));
}

/// The same file, but made for ARM by its header.
fn for_another_processor(program: &[u8]) -> Vec<u8> {
    let mut other = program.to_vec();
    other[18..20].copy_from_slice(&183u16.to_le_bytes());
    other
}

#[test]
fn arguments_and_environment_arrive_exactly() {
    let Some(place) = Place::new() else { return };
    let arguments = [
        "a  b",
        "",
        "$HOME",
        "'\"\\",
        "line\nend",
        "*",
        "--bind",
        "é",
    ];
    let mut order = place.order("/work/hostile", &["show"]);
    order.arguments.extend(arguments.map(Into::into));
    order.environment = vec![
        ("NAME".into(), "a = b\n".into()),
        ("EMPTY".into(), "".into()),
    ];
    let run = |order| {
        let sandbox = place.spawner.start(order).expect("a sandbox");
        sandbox.run(b"", PATIENCE).expect("a result").output
    };
    let mut expected: Vec<_> = arguments
        .iter()
        .map(|text| format!("argument {}:{text}\n", text.len()))
        .collect();
    for variable in ["EMPTY=", "NAME=a = b\n", "PATH=/usr/bin"] {
        expected.push(format!("variable {}:{variable}\n", variable.len()));
    }
    assert_eq!(Tried::new("show", &run(order.clone())).0, expected.concat());

    order.arguments.truncate(1);
    order.environment = vec![("PATH".into(), "/work".into())];
    let shown = Tried::new("show", &run(order.clone()));
    assert_eq!(shown.0, "variable 10:PATH=/work\n");

    for (name, value) in [("", "a"), ("A=B", "c"), ("A", "b\0PATH=/"), ("A\0", "b")] {
        order.environment = vec![(name.into(), value.into())];
        let result = place.spawner.start(order.clone());
        assert!(matches!(result, Err(Error::Invalid)), "{name:?} {value:?}");
    }
}

/// Rust ignores this signal for itself. A program has to get it as usual.
#[test]
fn no_signal_is_ignored_or_blocked() {
    let Some(place) = Place::new() else { return };
    let status = place.inside(&["read", "/proc/self/status"]);
    let status = status.found().expect("the status");
    for set in ["SigBlk", "SigIgn"] {
        assert!(
            status.contains(&format!("{set}:\t0000000000000000\n")),
            "{status}"
        );
    }
}

#[test]
fn input_reaches_the_program_and_ends() {
    let Some(place) = Place::new() else { return };
    // The most that a client may send: 16,000 characters of up to 4 bytes. And
    // more than a pipe holds.
    for size in [0, 1, 64_000, 300_000] {
        let input: Vec<u8> = (0..size).map(|n| (n % 251) as u8).collect();
        let sandbox = place.start(&["copy"]);
        let outcome = sandbox.run(&input, PATIENCE).expect("a result");
        assert_eq!(outcome.ended, Ended::Exit(0));
        // Also any byte that is no UTF-8 comes back as it was.
        assert_eq!(outcome.output, [b"RAN copy\n", &input[..]].concat());

        // And if the program never reads it.
        let sandbox = place.start(&["exit", "4"]);
        let outcome = sandbox.run(&input, PATIENCE).expect("a result");
        assert_eq!(outcome.ended, Ended::Exit(4));
    }
}

#[test]
fn time_runs_out() {
    let Some(place) = Place::new() else { return };
    for arguments in [&["sleep"][..], &["noise", "0"], &["linger"]] {
        let start = Instant::now();
        let sandbox = place.start(arguments);
        let outcome = sandbox.run(&[0; 100_000], Duration::from_millis(700));
        let outcome = outcome.expect("a result");
        assert_eq!(outcome.ended, Ended::Timeout, "{arguments:?}");
        // What came until then is there.
        Tried::new(arguments[0], &outcome.output);
        assert!(start.elapsed() < Duration::from_secs(3));
    }
}

#[test]
fn output_is_kept_up_to_a_limit() {
    let Some(place) = Place::new() else { return };
    let outcome = place.run(&["noise", "3000000"]);
    assert_eq!(outcome.ended, Ended::Exit(0), "it can write all of it");
    assert_eq!(outcome.output.len(), KEPT);
    assert!(outcome.cut);

    let outcome = place.run(&["noise", "500000"]);
    assert!(outcome.output.len() > 500_000 && !outcome.cut);
}

#[test]
fn a_closed_output_or_a_child_does_not_hold_up_the_answer() {
    let Some(place) = Place::new() else { return };
    let outcome = place.run(&["close"]);
    assert_eq!(outcome.ended, Ended::Exit(6));
    Tried::new("close", &outcome.output);
    assert!(outcome.duration >= Duration::from_millis(300));

    let start = Instant::now();
    let outcome = place.run(&["leave"]);
    assert_eq!(outcome.ended, Ended::Exit(5));
    Tried::new("leave", &outcome.output);
    // The rest of the output would be waited for as long as this.
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn a_starter_that_is_killed_is_said_to_be_lost() {
    let Some(place) = Place::new() else { return };
    for target in ["parent", "-1"] {
        let outcome = place.run(&["kill-and-stay", target, SIGKILL]);
        Tried::new("kill-and-stay", &outcome.output);
        assert_eq!(outcome.ended, Ended::StarterLost, "{target}");
    }
    // One that stands still reports nothing.
    let sandbox = place.start(&["kill", "parent", SIGSTOP]);
    let outcome = sandbox.run(b"", Duration::from_secs(1)).expect("a result");
    assert_eq!(Tried::new("kill", &outcome.output).found(), Some(""));
    assert_eq!(outcome.ended, Ended::Timeout);
}

/// What a program says has to have no effect on how it is said to have ended.
#[track_caller]
fn still_true(outcome: &Outcome) {
    // All of these programs forge "exit 0 1", and end with 42.
    assert_eq!(outcome.ended, Ended::Exit(42));
}

#[test]
fn a_report_cannot_be_forged() {
    let Some(place) = Place::new() else { return };
    // The way is real: into a pipe of another process, the same program writes.
    let mut other = Command::new("/usr/bin/sleep")
        .arg("20")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("sleep starts");
    let forged = outside(&["forge", &other.id().to_string()]);
    other.kill().expect("it runs");
    let mut written = String::new();
    let mut pipe = other.stdout.take().expect("its output");
    pipe.read_to_string(&mut written).expect("text");
    other.wait().expect("it ends");
    assert_eq!(written, "exit 0 1", "{forged:?}");

    // With a pair of sockets, it does not.
    let (_here, there) = UnixDatagram::pair().expect("a pair");
    let mut other = Command::new("/usr/bin/sleep")
        .arg("20")
        .stdin(Stdio::from(std::os::fd::OwnedFd::from(there)))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("sleep starts");
    let forged = outside(&["forge", &other.id().to_string()]);
    other.kill().expect("it runs");
    other.wait().expect("it ends");
    assert!(forged.0.contains("error ENXIO at 0\n"), "{forged:?}");

    // The starter: not even its list of open files.
    let outcome = place.run(&["forge", "parent"]);
    let forged = Tried::new("forge", &outcome.output);
    assert!(!forged.0.contains("wrote"), "{forged:?}");
    assert!(forged.0.contains("error EACCES at 0\n"), "{forged:?}");
    still_true(&outcome);

    // `bwrap` has the channel too, as its own input. Its messages can be
    // written to, and nobody reads them once the starter runs.
    let outcome = place.run(&["forge", "1"]);
    let forged = Tried::new("forge", &outcome.output);
    assert!(forged.0.contains("error ENXIO at 0\n"), "{forged:?}");
    for line in forged.0.lines().filter(|line| line.starts_with("wrote")) {
        let known = line == "wrote at 1 /dev/null" || line.starts_with("wrote at 2 pipe:");
        assert!(known || line.ends_with("anon_inode:[eventfd]"), "{line}");
    }
    still_true(&outcome);

    // Its own open files, and the report as text in the output.
    let outcome = place.run(&["forge-own"]);
    assert_eq!(
        Tried::new("forge-own", &outcome.output).0,
        "here\nexit 0 1\n"
    );
    still_true(&outcome);
}

#[test]
fn the_channel_cannot_be_taken_from_the_starter() {
    let Some(place) = Place::new() else { return };
    for how in ["file", "trace", "memory", "memory-file"] {
        // Each way works with a child of its own, inside too.
        assert!(outside(&["steal", how, "child"]).found().is_some(), "{how}");
        assert!(
            place.inside(&["steal", how, "child"]).found().is_some(),
            "{how}"
        );
        for from in ["parent", "1"] {
            let outcome = place.run(&["steal", how, from]);
            Tried::new("steal", &outcome.output).refused_with(&["EPERM", "EACCES"]);
        }
    }
    // Not even with a debugger set to less than it has to be: these only ask
    // whether the starter is closed to others.
    for file in ["environ", "maps", "auxv"] {
        let own = format!("/proc/self/{file}");
        assert!(place.inside(&["read", &own]).found().is_some());
        // 2 is the starter: see `other_processes_cannot_be_seen_or_reached`.
        let path = format!("/proc/2/{file}");
        place
            .inside(&["read", &path])
            .refused_with(&["EACCES", "EPERM"]);
    }
    place
        .inside(&["read", "/starter"])
        .refused_with(&["EACCES"]);
    place.inside(&["mode", "/starter"]).refused_with(&["EROFS"]);
}

/// A program can run the starter too. It has no channel then.
#[test]
fn a_second_starter_does_nothing() {
    let Some(place) = Place::new() else { return };
    let outcome = place.run_program("/starter", &["starter"]);
    assert_eq!(outcome.ended, Ended::Exit(1));
    assert!(outcome.output.is_empty());
}

/// It ends all processes that it can reach, so outside it must not even begin.
#[test]
fn the_starter_does_nothing_outside() {
    let output = Command::new(env!("CARGO_BIN_EXE_debug-sandbox-service"))
        .arg("starter")
        .stdin(Stdio::null())
        .output()
        .expect("it starts");
    assert_eq!(output.status.code(), Some(1));
    let message = String::from_utf8_lossy(&output.stderr);
    assert_eq!(message, "starter: this runs only in a sandbox\n");
}

/// Only in CI, where systemd-coredump is the handler: the journal says each time
/// that it ran. The folder of what it kept would prove nothing, as it also runs
/// and keeps nothing.
#[test]
fn a_crash_starts_no_handler() {
    let handler = std::fs::read_to_string("/proc/sys/kernel/core_pattern").expect("a pattern");
    if std::env::var_os("CI").is_none() || !handler.contains("systemd-coredump") {
        println!("SKIPPED: this needs CI, and there systemd-coredump. Here: {handler}");
        return;
    }
    let Some(place) = Place::new() else { return };
    let was_handled = |name: &str| {
        let journal = Command::new("/usr/bin/sudo")
            .args(["-n", "journalctl", "-t", "systemd-coredump", "-o", "cat"])
            .output()
            .expect("the journal");
        assert!(journal.status.success(), "{journal:?}");
        String::from_utf8_lossy(&journal.stdout).contains(&format!("({name})"))
    };
    let copy = |name: &str| {
        let path = place.work.path().join(name);
        std::fs::copy(hostile(), &path).expect("a copy");
        path
    };
    copy("crash-quiet");
    let outcome = place.run_program("/work/crash-quiet", &["crash"]);
    assert_eq!(outcome.ended, Ended::Signal(11));
    copy("crash-loudly");
    let outcome = place.run_program("/work/crash-loudly", &["crash-loudly"]);
    let loudly = Tried::new("crash-loudly", &outcome.output);
    assert!(loudly.found().is_some(), "it sets its own limit");
    assert_eq!(outcome.ended, Ended::Signal(11));

    // Outside, the handler does start.
    let path = copy("crash-outside");
    let status = Command::new(path).arg("crash").status();
    assert!(!status.expect("it starts").success());
    // A program can still set the limit to 0, and the handler runs. This is
    // open until such calls are refused, and then has to be turned round.
    let start = Instant::now();
    for name in ["crash-outside", "crash-loudly"] {
        while !was_handled(name) {
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "not handled: {name}"
            );
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    // The first of the three. Time for an entry that comes late.
    std::thread::sleep(Duration::from_secs(2));
    assert!(!was_handled("crash-quiet"), "the quiet one was handled");
}
