//! Limits for all processes of a sandbox, and for all sandboxes together. The
//! hostile programs take memory, processes and processors without end.
//!
//! The limits here are small, so that little happens if one does not hold. Still,
//! **none of these tests runs without `FLOODS=1`.**

mod common;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use common::{PATIENCE, Place, Tried, all_together, text};
use debug_sandbox_service::sandbox::groups::{Groups, Limits};
use debug_sandbox_service::sandbox::{Build, Ended, Error, KEPT, Kind, LARGEST, Limit, Outcome};

const SECOND: Duration = Duration::from_secs(1);

fn place() -> Option<Place> {
    common::floods().then(Place::new)?
}

fn limits(megabytes: u64) -> Limits {
    Limits {
        memory: megabytes * 1_000_000,
        ..Limits::ONE
    }
}

fn run(place: &Place, limits: Limits, arguments: &[&str]) -> Outcome {
    let mut order = place.order("/work/hostile", arguments);
    order.limits = limits;
    let sandbox = place.spawner.start(order).expect("a sandbox");
    sandbox.run(b"", PATIENCE).expect("a result")
}

/// What is still running in the group of a service.
fn groups_in(place: &Place) -> usize {
    let entries = fs::read_dir(&place.group).expect("the group");
    entries
        .filter(|entry| entry.as_ref().expect("an entry").path().is_dir())
        .count()
}

/// By the kernel's own count, which has those that are still ending too.
fn is_empty(place: &Place) -> bool {
    let events = fs::read_to_string(place.group.join("cgroup.events"));
    events.expect("the events").contains("populated 0")
}

fn soon(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < 5 * SECOND, "not soon: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Nothing is started here.
#[test]
fn a_flood_has_to_be_allowed() {
    common::check(&["sleep"]);
    if std::env::var_os("FLOODS").is_none() {
        for what in [&["eat", "0"][..], &["bomb"]] {
            assert!(std::panic::catch_unwind(|| common::check(what)).is_err());
        }
    }
}

#[test]
fn memory_has_a_limit() {
    let Some(place) = place() else { return };
    // Without a limit for swap, this would go on into it and end well.
    let outcome = run(&place, limits(60), &["eat", "100"]);
    Tried::new("eat", &outcome.output);
    assert_eq!(outcome.ended, Ended::Limit(Limit::Memory));
    let outcome = run(&place, limits(200), &["eat", "100"]);
    assert!(Tried::new("eat", &outcome.output).found().is_some());
    assert_eq!(outcome.ended, Ended::Exit(0));

    let outcome = run(&place, limits(60), &["eat", "0"]);
    assert_eq!(outcome.ended, Ended::Limit(Limit::Memory));

    // Four children with 30 MB each. The program itself goes on.
    for _ in 0..10 {
        let outcome = run(&place, limits(60), &["eat-together", "4", "30"]);
        let tried = Tried::new("eat-together", &outcome.output);
        assert!(!tried.0.ends_with("0 of 4 did not end well\n"), "{tried:?}");
        assert_eq!(outcome.ended, Ended::Exit(0));
        assert_eq!(outcome.reached, [Limit::Memory]);
    }
    let outcome = run(&place, limits(200), &["eat-together", "4", "30"]);
    let tried = Tried::new("eat-together", &outcome.output);
    assert!(tried.0.ends_with("0 of 4 did not end well\n"), "{tried:?}");
    assert_eq!(outcome.reached, []);
}

/// Otherwise the kernel can end the starter, or a program before its children,
/// and nobody gets to know how it ended.
#[test]
fn the_program_and_its_children_end_before_the_starter() {
    // It takes nothing, so it runs everywhere.
    let Some(place) = Place::new() else { return };
    // The starter has the number of its children while it starts them, and for a
    // moment after that. So this waits.
    let script = "cat /proc/self/oom_score_adj /proc/$$/oom_score_adj
        while [ $(cat /proc/2/oom_score_adj) = 1000 ]; do sleep 0.01; done
        cat /proc/2/oom_score_adj";
    let order = place.order("/usr/bin/sh", &["-c", script]);
    let sandbox = place.spawner.start(order).expect("a sandbox");
    let outcome = sandbox.run(b"", PATIENCE).expect("a result");
    let output = String::from_utf8(outcome.output).expect("text");
    let usual = fs::read_to_string("/proc/self/oom_score_adj").expect("a number");
    assert_eq!(output, format!("1000\n1000\n{usual}"));
}

/// Another signal 9 is not taken for a limit.
#[test]
fn only_what_was_ended_for_memory_is_said_to_be() {
    let Some(place) = place() else { return };
    let outcome = run(&place, limits(60), &["kill-and-stay", "0", "9"]);
    assert_eq!(outcome.ended, Ended::Signal(9));
}

#[test]
fn folders_in_memory_count() {
    let Some(place) = place() else { return };
    let source = common::folder();
    for folder in ["/tmp", "/dev/shm", "/out"] {
        let flood = |megabytes| {
            let mut order = place.order("/work/hostile", &["flood", folder]);
            order.limits = limits(megabytes);
            order.kind = Kind::Build(Build {
                source: source.path().to_owned(),
                output: "result".into(),
            });
            let sandbox = place.spawner.start(order).expect("a sandbox");
            sandbox.run(b"", PATIENCE).expect("a result")
        };
        // Each has 64 MB.
        let outcome = flood(40);
        Tried::new("flood", &outcome.output);
        assert_eq!(outcome.ended, Ended::Limit(Limit::Memory), "{folder}");
        let outcome = flood(100);
        let tried = Tried::new("flood", &outcome.output);
        assert!(tried.0.ends_with(" ENOSPC\n"), "{folder}: {tried:?}");
        assert_eq!(outcome.ended, Ended::Exit(0));
    }
}

#[test]
fn processes_have_a_limit() {
    let Some(place) = place() else { return };
    let outcome = run(&place, limits(200), &["children"]);
    // With the program itself, these are 64.
    assert_eq!(Tried::new("children", &outcome.output).0, "63 EAGAIN\n");
    assert_eq!(outcome.ended, Ended::Exit(0));
    assert_eq!(outcome.reached, [Limit::Processes]);
    // Just as many as there may be.
    let outcome = run(&place, limits(200), &["spin", "63"]);
    assert_eq!((outcome.ended, outcome.reached), (Ended::Exit(0), vec![]));
    soon("all children are gone", || groups_in(&place) == 0);
}

#[test]
fn others_are_answered_while_one_takes_all() {
    let Some(place) = place() else { return };
    for hostile in [
        &["bomb"][..],
        &["eat", "0"],
        &["spin", "60"],
        &["noise", "0"],
        &["grow", "/tmp/file", ""],
    ] {
        thread::scope(|scope| {
            let bad = scope.spawn(|| {
                let mut order = place.order("/work/hostile", hostile);
                order.limits = limits(100);
                let sandbox = place.spawner.start(order).expect("a sandbox");
                sandbox.run(b"", 2 * SECOND).expect("a result")
            });
            for _ in 0..5 {
                let start = Instant::now();
                let outcome = place.run(&["exit", "3"]);
                assert_eq!(outcome.ended, Ended::Exit(3));
                let time = start.elapsed();
                assert!(time < SECOND, "{hostile:?}: {time:?}");
                thread::sleep(Duration::from_millis(200));
            }
            let outcome = bad.join().expect("a result");
            Tried::new(hostile[0], &outcome.output);
            println!("{hostile:?}: {:?}, {:?}", outcome.ended, outcome.reached);
        });
        soon("all are gone", || groups_in(&place) == 0);
    }
}

#[test]
fn processors_have_a_limit() {
    let Some(place) = place() else { return };
    let used = |processor| {
        let one = Limits {
            processor,
            ..limits(100)
        };
        let outcome = run(&place, one, &["spin", "4"]);
        let tried = Tried::new("spin", &outcome.output);
        tried.0.trim_end().parse::<u32>().expect("a number")
    };
    let (little, more) = (used(30), used(150));
    println!("with 0.3 and 1.5 processors: {little} and {more} hundredths");
    assert!(little < 60, "{little}");
    assert!(more > 2 * little, "{little} and {more}");
}

#[test]
fn all_together_have_a_limit() {
    let both = |megabytes: u64| {
        let mut all = all_together();
        all.memory = megabytes * 1_000_000;
        let place = common::floods().then(|| Place::with(all))??;
        // Each stays below its own limit.
        let run_one = || run(&place, limits(100), &["eat-together", "1", "70"]);
        let (first, second) = thread::scope(|scope| {
            let other = scope.spawn(run_one);
            (run_one(), other.join().expect("a result"))
        });
        let well = |outcome: &Outcome| {
            let tried = Tried(String::from_utf8_lossy(&outcome.output).into());
            tried.0.ends_with("0 of 1 did not end well\n")
        };
        Some([first, second].iter().filter(|one| well(one)).count())
    };
    let Some(count) = both(300) else { return };
    assert_eq!(count, 2);
    assert!(both(100).expect("a group") < 2);
}

/// In the first moment, the process is not in its group yet, and `bwrap` does not
/// follow the service.
#[test]
fn a_sandbox_can_be_ended_at_once() {
    let Some(place) = place() else { return };
    // Later and later, so that it is met at each step of its way.
    let waits = || (0..100).map(|round| Duration::from_micros(round * 100));
    for wait in waits() {
        let mut sandbox = place.start(&["linger"]);
        thread::sleep(wait);
        sandbox.end().expect("all ends");
        assert_eq!(groups_in(&place), 0, "{wait:?}");
        assert!(is_empty(&place), "{wait:?}");
    }
    // Dropped only. That does not wait, so there can be some at a time.
    for wait in waits() {
        let sandbox = place.start(&["linger"]);
        thread::sleep(wait);
        drop(sandbox);
    }
    soon("all are gone", || groups_in(&place) == 0);
    assert!(is_empty(&place));
    // None got away out of its group either.
    let path = text(place.work.path()).to_owned();
    let processes = fs::read_dir("/proc").expect("the processes");
    for process in processes {
        let about = process.expect("an entry").path().join("mountinfo");
        let about = fs::read_to_string(about).unwrap_or_default();
        assert!(!about.contains(&path), "a sandbox is left");
    }
}

#[test]
fn one_that_is_frozen_can_be_ended() {
    let Some(place) = place() else { return };
    let mut sandbox = place.start(&["linger"]);
    thread::sleep(Duration::from_millis(300));
    let group = only_group(&place);
    fs::write(group.join("cgroup.freeze"), "1").expect("it can be frozen");
    soon("it is frozen", || {
        let events = fs::read_to_string(group.join("cgroup.events"));
        events.is_ok_and(|events| events.contains("frozen 1"))
    });
    sandbox.end().expect("it ends");
    assert_eq!(groups_in(&place), 0);
}

fn only_group(place: &Place) -> std::path::PathBuf {
    let entries = fs::read_dir(&place.group).expect("the group");
    let mut groups = entries
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.is_dir());
    groups.next().expect("a group")
}

/// A process that the kernel cannot end now cannot be made here. A group in the
/// group does the same: it cannot be deleted.
#[test]
fn one_that_cannot_end_holds_up_nobody() {
    let Some(place) = place() else { return };
    let mut sandbox = place.start(&["linger"]);
    let group = only_group(&place);
    let obstacle = group.join("obstacle");
    fs::create_dir(&obstacle).expect("a group");

    let start = Instant::now();
    sandbox.end().expect_err("it cannot end");
    assert!(start.elapsed() < 3 * SECOND);
    let start = Instant::now();
    drop(sandbox);
    assert!(start.elapsed() < SECOND / 10, "{:?}", start.elapsed());

    for _ in 0..5 {
        let start = Instant::now();
        assert_eq!(place.run(&["exit", "3"]).ended, Ended::Exit(3));
        assert!(start.elapsed() < SECOND);
    }
    assert!(group.exists());
    fs::remove_dir(&obstacle).expect("it is empty");
    soon("it is tried again", || !group.exists());
}

#[test]
fn without_its_limits_nothing_starts() {
    let Some(place) = place() else { return };
    // The kernel refuses this one.
    let mut order = place.order("/work/hostile", &["exit", "0"]);
    order.limits.processor = 0;
    match place.spawner.start(order) {
        Err(Error::Failed(error)) => assert!(error.to_string().starts_with("cpu.max"), "{error}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(groups_in(&place), 0);

    // And without its group, what should go into it does not go on.
    let mark = place.work.path().join("mark");
    let enter = |group: &Path| {
        Command::new(env!("CARGO_BIN_EXE_debug-sandbox-service"))
            .arg("enter")
            .arg(group)
            .args(["/usr/bin/touch", text(&mark)])
            .status()
            .expect("it starts")
    };
    assert!(!enter(Path::new("/sys/fs/cgroup/missing")).success());
    assert!(!enter(place.work.path()).success());
    assert!(!mark.exists());
    let group = place.group.join("ours");
    fs::create_dir(&group).expect("a group");
    assert!(enter(&group).success() && mark.exists());
    fs::remove_dir(&group).expect("it is empty");
}

/// Not ended by its own service, as that one crashed.
#[test]
fn what_an_earlier_service_left_is_ended() {
    if !common::floods() {
        return;
    }
    let Some(first) = common::groups(all_together()) else {
        return;
    };
    let group = first.group(Limits::ONE).expect("a group");
    fs::create_dir(group.path().join("below")).expect("a group below it");
    let mut left = Command::new(env!("CARGO_BIN_EXE_debug-sandbox-service"))
        .arg("enter")
        .arg(group.path())
        .args(["/usr/bin/sleep", "60"])
        .spawn()
        .expect("it starts");
    let members = || fs::read_to_string(group.path().join("cgroup.procs"));
    soon("it is in the group", || {
        members().is_ok_and(|all| !all.is_empty())
    });

    let name = first.path().file_name().expect("a name");
    let second = Groups::new(name.to_str().expect("text"), all_together());
    let second = second.expect("a group");
    assert!(!group.path().exists() && second.path().exists());
    let status = left.wait().expect("it ended");
    assert_eq!(
        std::os::unix::process::ExitStatusExt::signal(&status),
        Some(9)
    );
}

#[test]
fn the_service_gets_its_turn_first() {
    let Some(place) = place() else { return };
    let weight = |group: &Path| {
        let weight = fs::read_to_string(group.join("cpu.weight")).expect("a weight");
        weight.trim_end().parse::<u32>().expect("a number")
    };
    let own = fs::read_to_string("/proc/self/cgroup").expect("the group");
    let own = own.trim_end().strip_prefix("0::/").expect("version 2");
    let own = weight(&Path::new("/sys/fs/cgroup").join(own));
    assert_eq!(own, 10 * weight(&place.group));
}

#[test]
fn output_has_a_limit() {
    let Some(place) = place() else { return };
    let start = Instant::now();
    let outcome = place.run(&["noise", "0"]);
    Tried::new("noise", &outcome.output);
    assert_eq!(outcome.ended, Ended::Limit(Limit::Output));
    assert_eq!(outcome.output.len(), KEPT);
    assert_eq!(outcome.reached, []);
    assert!(start.elapsed() < 5 * SECOND);

    // Both together.
    let size = |outcome: &Outcome| outcome.output.len() + outcome.errors.len();
    let outcome = place.run(&["noise-both", "3000000"]);
    assert_eq!(outcome.ended, Ended::Limit(Limit::Output));
    assert_eq!(size(&outcome), KEPT);
    assert!(outcome.output.len() > KEPT / 4 && outcome.errors.len() > KEPT / 4);

    let first = "RAN noise-both\n".len();
    let outcome = place.run(&["noise-both", &(KEPT - 1000).to_string()]);
    assert_eq!(outcome.ended, Ended::Exit(0));
    assert_eq!(size(&outcome), KEPT - 1000 + first);
    assert_eq!(outcome.reached, []);

    // So little over it that the program can end by itself before that is seen.
    for _ in 0..10 {
        let outcome = place.run(&["noise-both", &KEPT.to_string()]);
        assert_eq!(size(&outcome), KEPT);
        match outcome.ended {
            Ended::Limit(Limit::Output) => assert_eq!(outcome.reached, []),
            Ended::Exit(0) => assert_eq!(outcome.reached, [Limit::Output]),
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn a_file_has_a_limit() {
    let Some(place) = place() else { return };
    for path in ["/tmp/file", "/dev/shm/file"] {
        let outcome = place.run(&["grow", path, ""]);
        assert_eq!(Tried::new("grow", &outcome.output).0, "", "{path}");
        assert_eq!(outcome.ended, Ended::Limit(Limit::FileSize), "{path}");

        // One that ignores the signal cannot write more either, and cannot raise
        // the limit.
        let outcome = place.run(&["grow", path, "on"]);
        let tried = Tried::new("grow", &outcome.output);
        assert_eq!(tried.0, format!("{LARGEST} EFBIG\n"), "{path}");
        assert_eq!(outcome.ended, Ended::Exit(0));
    }
}
