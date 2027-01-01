//! The one file that comes out of a sandbox. What a hostile builder leaves in
//! its place must never make the service wait, or read something else.

mod common;

use std::path::Path;

use common::{PATIENCE, Place, Tried, folder, outside, text};
use debug_sandbox_service::files::{Folder, Home};
use debug_sandbox_service::sandbox::{
    Build, Ended, Error, Kind, LARGEST, Limit, NoFile, Order, Outcome,
};

/// A place with sources.
struct Workshop {
    place: Place,
    source: Folder,
    // Deleted after the folders in it.
    _home: Home,
}

impl Workshop {
    fn new() -> Option<Workshop> {
        let place = Place::new()?;
        let home = Home::new(Path::new("/var/tmp")).expect("a folder of the service");
        Some(Workshop {
            place,
            source: home.folder().expect("a folder"),
            _home: home,
        })
    }

    fn order(&self, program: &str, arguments: &[&str]) -> Order {
        let mut order = self.place.order(program, arguments);
        order.kind = Kind::Build(Build {
            source: self.source.path().to_owned(),
            output: "result".into(),
        });
        order
    }

    fn build(&self, program: &str, arguments: &[&str]) -> Outcome {
        let sandbox = self.place.spawner.start(self.order(program, arguments));
        let outcome = sandbox.expect("a sandbox").run(b"", PATIENCE);
        outcome.expect("a result")
    }

    /// The hostile program leaves something there, and ends with 0.
    #[track_caller]
    fn make(&self, kind: &str, more: &str) -> (Tried, Result<Vec<u8>, NoFile>) {
        let outcome = self.build("/work/hostile", &["make", kind, "/out/result", more]);
        assert_eq!(outcome.ended, Ended::Exit(0), "{kind}");
        let file = outcome.file.expect("something is said of the file");
        (Tried::new("make", &outcome.output), file)
    }
}

#[test]
fn only_a_file_comes_back() {
    let Some(shop) = Workshop::new() else { return };
    let (tried, file) = shop.make("text", "content");
    assert!(tried.found().is_some());
    assert_eq!(file, Ok(b"content".to_vec()));

    let outside_folder = folder();
    let secret = outside_folder.path().join("secret");
    std::fs::write(&secret, "the secret").expect("a file");
    for (kind, more) in [
        ("link", text(&secret)),
        ("link", "/usr/bin/true"),
        ("link", "/proc/self/exe"),
        ("pipe", ""),
        ("socket", ""),
        ("folder", ""),
    ] {
        let (tried, file) = shop.make(kind, more);
        assert!(tried.found().is_some(), "{kind} was not made: {tried:?}");
        assert_eq!(file, Err(NoFile::NotAFile), "{kind} {more}");
    }
    let (tried, file) = shop.make("closed", "");
    assert!(tried.found().is_some());
    assert_eq!(file, Err(NoFile::Unreadable));

    // It may make no device, and no second name for a file elsewhere.
    for (kind, more, error) in [
        ("device", "", "EPERM"),
        ("hard-link", "/usr/bin/true", "EXDEV"),
        ("hard-link", "/work/hostile", "EXDEV"),
    ] {
        let (tried, file) = shop.make(kind, more);
        tried.refused_with(&[error]);
        assert_eq!(file, Err(NoFile::Missing), "{kind}");
    }

    // The danger is real: outside, who reads the link gets the secret.
    let link = outside_folder.path().join("link");
    let made = outside(&["make", "link", text(&link), text(&secret)]);
    assert!(made.found().is_some());
    assert_eq!(std::fs::read(&link).expect("a text"), b"the secret");
}

#[test]
fn a_file_has_a_size() {
    let Some(shop) = Workshop::new() else { return };
    let (_, file) = shop.make("text", "");
    assert_eq!(file, Ok(Vec::new()));
    let (_, file) = shop.make("sparse", &LARGEST.to_string());
    assert!(file.is_ok_and(|file| file.len() == LARGEST as usize));
    // One byte more, more than 32 bits, and as much as a file can have.
    for size in [u64::from(LARGEST) + 1, 1 << 33, i64::MAX as u64] {
        let size = size.to_string();
        let arguments = ["make", "sparse", "/out/result", &size];
        let outcome = shop.build("/work/hostile", &arguments);
        assert_eq!(outcome.ended, Ended::Limit(Limit::FileSize), "{size}");
        assert_eq!(outcome.file, None);
    }
}

#[test]
fn all_files_together_have_a_size() {
    if !common::floods() {
        return;
    }
    let Some(shop) = Workshop::new() else { return };
    let outcome = shop.build("/work/hostile", &["flood", "/out"]);
    let flood = Tried::new("flood", &outcome.output);
    assert!(
        ["63 ENOSPC\n", "64 ENOSPC\n"].contains(&flood.0.as_str()),
        "{flood:?}"
    );
    assert_eq!(outcome.file, Some(Err(NoFile::Missing)));
}

#[test]
fn nothing_comes_from_a_builder_that_failed() {
    let Some(shop) = Workshop::new() else { return };
    let outcome = shop.build("/work/hostile", &["make-and-fail", "text", "/out/result"]);
    assert_eq!(outcome.ended, Ended::Exit(3));
    assert!(
        Tried::new("make-and-fail", &outcome.output)
            .found()
            .is_some()
    );
    assert_eq!(outcome.file, None);

    // And none if nothing was wanted.
    let outcome = shop.place.run(&["make", "text", "/tmp/result", "text"]);
    assert_eq!(outcome.ended, Ended::Exit(0));
    assert_eq!(outcome.file, None);
}

/// A child that goes on after the builder has ended.
#[test]
fn the_file_stands_still_while_it_is_read() {
    let Some(shop) = Workshop::new() else { return };
    let at_work = |tried: &Tried| assert_eq!(tried.0, "the child is at work\n");
    let mut changed = 0;
    for _ in 0..10 {
        let (tried, file) = shop.make("changing", "15000000");
        at_work(&tried);
        // Each round begins at the start, so a file that stands still has the
        // round that was ended, and behind it the one before.
        let file = file.expect("a file");
        let pages: Vec<_> = file.chunks(4096).map(|page| page[0]).collect();
        let changes = pages.windows(2).filter(|two| two[0] != two[1]).count();
        assert!(changes <= 1, "it was written while it was read: {changes}");
        changed += changes;

        let (tried, file) = shop.make("growing", "");
        at_work(&tried);
        match file {
            Ok(file) => assert!(file.iter().all(|byte| *byte == b'x')),
            Err(reason) => assert_eq!(reason, NoFile::TooLarge),
        }

        let (tried, file) = shop.make("exchanged", "/usr/bin/true");
        at_work(&tried);
        match file {
            Ok(file) => assert_eq!(file, b"good"),
            Err(reason) => assert_eq!(reason, NoFile::NotAFile),
        }
    }
    println!("ended in the middle of a round: {changed} of 10");
}

#[test]
fn a_wanted_file_has_a_plain_name() {
    let Some(shop) = Workshop::new() else { return };
    let long = "a".repeat(101);
    for name in [
        "",
        ".",
        "..",
        "../tmp/a",
        "/etc/passwd",
        "a/b",
        "-o",
        ".a",
        "a b",
        "a\n",
        "a\0b",
        "é",
        &long,
    ] {
        let mut order = shop.order("/work/hostile", &["exit", "0"]);
        let Kind::Build(build) = &mut order.kind else {
            panic!("a build")
        };
        build.output = name.into();
        let result = shop.place.spawner.start(order);
        assert!(matches!(result, Err(Error::Invalid)), "{name:?}");
    }
    // What else lies in `/out` does not matter.
    let script = "cd /out && touch -- -rf '  ' \"$(printf 'a\\nb\\377')\" && echo good > result";
    let outcome = shop.build("/bin/sh", &["-c", script]);
    assert_eq!(outcome.file, Some(Ok(b"good\n".to_vec())));
}

#[test]
fn sources_can_be_read_and_not_written() {
    let Some(mut shop) = Workshop::new() else {
        return;
    };
    shop.source.write("a.s", b"text").expect("a source");
    let outcome = shop.build("/work/hostile", &["read", "/src/a.s"]);
    let read = Tried::new("read", &outcome.output);
    assert_eq!(read.found(), Some("text"));
    for (what, path) in [
        ("create", "/src/new"),
        ("remove", "/src/a.s"),
        ("mode", "/src/a.s"),
    ] {
        let outcome = shop.build("/work/hostile", &[what, path]);
        Tried::new(what, &outcome.output).refused_with(&["EROFS"]);
    }
    // They are not there for a program that only runs.
    for path in ["/src", "/out"] {
        shop.place.inside(&["list", path]).refused_with(&["ENOENT"]);
    }
}

/// An ordinary build, from the source to the end of the program.
#[test]
fn a_program_is_assembled_linked_and_run() {
    let Some(mut shop) = Workshop::new() else {
        return;
    };
    let source = ".include \"number.inc\"\n.globl _start\n_start:\n\
                  mov $NUMBER, %edi\nmov $60, %eax\nsyscall\n";
    shop.source
        .write("seven.s", source.as_bytes())
        .expect("a source");
    shop.source
        .write("number.inc", b".equ NUMBER, 7\n")
        .expect("an include");

    let build = |shop: &Workshop, work: &Folder, program: &str, arguments: &[&str]| {
        let mut order = shop.order(program, arguments);
        order.work = work.path().to_owned();
        let sandbox = shop.place.spawner.start(order).expect("a sandbox");
        let outcome = sandbox.run(b"", PATIENCE).expect("a result");
        let messages = String::from_utf8_lossy(&outcome.errors).into_owned();
        outcome.file.expect(&messages).expect("a file")
    };
    let home = Home::new(Path::new("/var/tmp")).expect("a folder of the service");
    let mut work = home.folder().expect("a build folder");

    let object = build(
        &shop,
        &work,
        "/usr/bin/as",
        &["-I", "/src", "-o", "/out/result", "/src/seven.s"],
    );
    work.write("seven.o", &object).expect("room");
    let program = build(
        &shop,
        &work,
        "/usr/bin/ld",
        &["-o", "/out/result", "/work/seven.o"],
    );
    work.write("seven", &program).expect("room");

    let run = |work: &Folder, name: &str| {
        let mut order = shop.place.order(&format!("/work/{name}"), &[]);
        order.work = work.path().to_owned();
        let sandbox = shop.place.spawner.start(order).expect("a sandbox");
        sandbox.run(b"", PATIENCE).expect("a result")
    };
    assert_eq!(run(&work, "seven").ended, Ended::Exit(7));

    shop.source
        .write("eight.c", b"int main(void) { return 8; }\n")
        .expect("a source");
    let program = build(
        &shop,
        &work,
        "/usr/bin/cc",
        &["-o", "/out/result", "/src/eight.c"],
    );
    work.write("eight", &program).expect("room");
    assert_eq!(run(&work, "eight").ended, Ended::Exit(8));
    assert_eq!(
        work.names().collect::<Vec<_>>(),
        ["eight", "seven", "seven.o"]
    );
}

/// Building is running hostile code.
#[test]
fn a_hostile_source_gets_nothing_from_outside() {
    let Some(mut shop) = Workshop::new() else {
        return;
    };
    let outside_folder = folder();
    let secret = outside_folder.path().join("secret");
    std::fs::write(&secret, "the-secret").expect("a file");
    let secret = text(&secret);
    let here = folder();
    let result = here.path().join("result");

    // Each way works outside, so it is the sandbox that stands against it.
    let sources = [
        ("a.s", "/usr/bin/as", format!(".incbin \"{secret}\"\n")),
        ("b.c", "/usr/bin/cc", format!("#include \"{secret}\"\n")),
    ];
    for (name, program, source) in &sources {
        shop.source
            .write(name, source.as_bytes())
            .expect("a source");
        let path = shop.source.path().join(name);
        let output = std::process::Command::new(program)
            .args(["-c", "-o"])
            .args([&result, &path])
            .output();
        let output = output.expect("it starts");
        let mut all = output.stderr;
        all.extend(std::fs::read(&result).unwrap_or_default());
        // `cc` quotes it in its message.
        assert!(has_secret(&all), "{name}");

        let outcome = shop.build(
            program,
            &["-c", "-o", "/out/result", &format!("/src/{name}")],
        );
        assert_eq!(outcome.ended, Ended::Exit(1), "{name}");
        assert!(!has_secret(&outcome.errors) && outcome.file.is_none());
        let errors = String::from_utf8_lossy(&outcome.errors);
        assert!(
            errors.contains("o such file") || errors.contains("not found"),
            "{errors}"
        );
    }

    // `-wrapper` runs any program in the place of the compiler's own. It puts a
    // link there, and says that all went well.
    let script = format!("#!/bin/sh\necho wrapper ran\nln -sf {secret} /out/result\n");
    shop.source
        .write("w.sh", script.as_bytes())
        .expect("a script");
    shop.source.write("c.c", b"int a;\n").expect("a source");
    let outcome = shop.build(
        "/usr/bin/cc",
        &[
            "-wrapper",
            "/src/w.sh",
            "-c",
            "-o",
            "/out/result",
            "/src/c.c",
        ],
    );
    assert!(outcome.output.starts_with(b"wrapper ran\n"));
    assert_eq!(outcome.ended, Ended::Exit(0));
    assert_eq!(outcome.file, Some(Err(NoFile::NotAFile)));
}

fn has_secret(text: &[u8]) -> bool {
    text.windows(10).any(|part| part == b"the-secret")
}
