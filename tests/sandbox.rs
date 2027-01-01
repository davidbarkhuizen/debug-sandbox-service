//! The sandbox against a hostile program: `tests/programs/hostile.c`.
//!
//! **A test that passes because its program never ran proves nothing.** So
//! [`common::Tried`] exists only if the program said that it ran, and each try is made
//! outside the sandbox too, where it has to work. Where it cannot work there
//! either, the test says what stands in its place.

mod common;

use std::fs::Permissions;
use std::io::Read;
use std::net::TcpListener;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{SocketAddr, UnixListener};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use common::{Place, Tried, all_together, folder, groups, hostile, outside, spawner_with, text};
use debug_sandbox_service::files::Home;
use debug_sandbox_service::sandbox::{BWRAP, Ended, Error, Spawner};
use debug_sandbox_service::service::problems_here;

#[test]
fn files_of_the_user_are_not_there() {
    let Some(place) = Place::new() else { return };
    let home = std::env::var("HOME").expect("a home");
    let secret = folder();
    let secret = secret.path().join("secret");
    std::fs::write(&secret, "the secret").expect("a file");
    let secret = text(&secret);

    for path in [home.as_str(), "/home", "/etc/ssl", "/var", "/run", "/sys"] {
        assert!(outside(&["list", path]).found().is_some(), "{path}");
        place.inside(&["list", path]).refused_with(&["ENOENT"]);
    }
    for path in ["/etc/passwd", "/etc/hostname", secret] {
        assert!(outside(&["read", path]).found().is_some(), "{path}");
        place.inside(&["read", path]).refused_with(&["ENOENT"]);
    }
    // By ways round: the first process, the folder above, the own folder.
    for start in [
        "/proc/1/root",
        "/proc/1/cwd/..",
        "/work/..",
        "/proc/self/root/../..",
    ] {
        let path = format!("{start}{secret}");
        place.inside(&["read", &path]).refused_with(&["ENOENT"]);
    }
    for start in [
        "/proc/self/root",
        "/proc/self/cwd/../../../../../../../../..",
    ] {
        let path = format!("{start}{secret}");
        assert_eq!(outside(&["read", &path]).found(), Some("the secret"));
        place.inside(&["read", &path]).refused_with(&["ENOENT"]);
    }
}

#[test]
fn a_link_in_the_build_folder_leads_nowhere() {
    let Some(place) = Place::new() else { return };
    let secret = folder();
    let secret = secret.path().join("secret");
    std::fs::write(&secret, "the secret").expect("a file");
    let link = place.work.path().join("link");
    std::os::unix::fs::symlink(&secret, &link).expect("a link");

    assert_eq!(outside(&["read", text(&link)]).found(), Some("the secret"));
    place
        .inside(&["read", "/work/link"])
        .refused_with(&["ENOENT"]);
}

/// A new folder or device there would be a surprise, so this names them all.
#[test]
fn nothing_else_is_there() {
    let Some(place) = Place::new() else { return };
    let list = |path| {
        let tried = place.inside(&["list", path]);
        let mut names: Vec<_> = tried
            .found()
            .expect(path)
            .lines()
            .map(String::from)
            .collect();
        names.sort();
        names.join(" ")
    };
    assert_eq!(list("/"), "bin dev etc lib lib64 proc starter tmp usr work");
    assert_eq!(list("/etc"), "alternatives");
    assert_eq!(list("/work"), "hostile");
    assert_eq!(list("/tmp"), "");
    assert_eq!(
        list("/dev"),
        "core fd full null ptmx pts random shm stderr stdin stdout tty urandom zero"
    );
}

#[test]
fn only_tmp_and_shared_memory_can_be_written() {
    let Some(place) = Place::new() else { return };
    let work = place.work.path().join("new");
    assert!(outside(&["create", text(&work)]).found().is_some());
    std::fs::remove_file(&work).expect("the file is there");

    for path in ["/tmp/new", "/dev/shm/new"] {
        assert!(place.inside(&["create", path]).found().is_some(), "{path}");
    }
    for path in [
        "/new",
        "/usr/new",
        "/usr/bin/new",
        "/work/new",
        "/etc/new",
        "/dev/new",
    ] {
        place.inside(&["create", path]).refused_with(&["EROFS"]);
    }
    // The same account owns this, so only the sandbox stands in the way.
    let file = place.work.path().join("file");
    std::fs::write(&file, "").expect("a file");
    for what in ["change", "mode", "remove"] {
        place.inside(&[what, "/work/file"]).refused_with(&["EROFS"]);
    }
    assert!(!work.exists());
    for what in ["change", "mode", "remove"] {
        assert!(outside(&[what, text(&file)]).found().is_some(), "{what}");
    }
}

/// Folders in memory take memory of the machine.
#[test]
fn what_can_be_written_has_a_size() {
    if !common::floods() {
        return;
    }
    let Some(place) = Place::new() else { return };
    for path in ["/tmp/new", "/dev/shm/new"] {
        assert!(place.inside(&["room", path, "60"]).found().is_some());
        place
            .inside(&["room", path, "65"])
            .refused_with(&["ENOSPC"]);
    }
}

#[test]
fn no_network_and_no_sockets_of_the_machine() {
    let Some(place) = Place::new() else { return };
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener
        .local_addr()
        .expect("its address")
        .port()
        .to_string();
    let tcp = ["tcp", "127.0.0.1", &port];
    assert!(outside(&tcp).found().is_some());
    place.inside(&tcp).refused_with(&["ECONNREFUSED"]);

    // As those of D-Bus, and of systemd-resolved, which would ask the network.
    let sockets = folder();
    let path = sockets.path().join("socket");
    let _with_file = UnixListener::bind(&path).expect("a socket");
    assert!(outside(&["unix", text(&path)]).found().is_some());
    place
        .inside(&["unix", text(&path)])
        .refused_with(&["ENOENT"]);

    let name = format!("sandbox-test-{}", std::process::id());
    let address = SocketAddr::from_abstract_name(&name).expect("a name");
    let _without_file = UnixListener::bind_addr(&address).expect("a socket");
    let unix = ["unix", &format!("@{name}")];
    assert!(outside(&unix).found().is_some());
    place.inside(&unix).refused_with(&["ECONNREFUSED"]);

    let devices = place.inside(&["read", "/proc/net/dev"]);
    let devices: Vec<_> = devices.found().expect("a list").lines().skip(2).collect();
    assert_eq!(devices.len(), 1, "{devices:?}");
    assert!(devices[0].trim_start().starts_with("lo:"));
}

/// An address that belongs to nobody. Nothing is sent to it.
#[test]
fn there_is_no_way_to_the_internet() {
    let Some(place) = Place::new() else { return };
    let route = ["route", "192.0.2.1"];
    if outside(&route).found().is_none() {
        assert!(std::env::var_os("CI").is_none(), "CI has no network");
        println!("SKIPPED: this machine has no network now, so this shows nothing");
        return;
    }
    place.inside(&route).refused_with(&["ENETUNREACH"]);
}

#[test]
fn other_processes_cannot_be_seen_or_reached() {
    let Some(place) = Place::new() else { return };
    // Its number is too high for one inside, where they begin with 1.
    let mut other = Command::new("/usr/bin/sleep")
        .arg("60")
        .spawn()
        .expect("sleep");
    let number = other.id().to_string();
    let folder = format!("/proc/{number}");
    let tried =
        |run: &dyn Fn(&[&str]) -> Tried| (run(&["signal", &number]), run(&["list", &folder]));
    let (signal, list) = tried(&outside);
    let (signal_inside, list_inside) = tried(&|arguments| place.inside(arguments));
    other.kill().expect("it runs");
    other.wait().expect("it ends");

    assert!(signal.found().is_some() && list.found().is_some());
    signal_inside.refused_with(&["ESRCH"]);
    list_inside.refused_with(&["ENOENT"]);

    let all = place.inside(&["list", "/proc"]);
    let all = all.found().expect("a list").lines();
    let numbers: Vec<_> = all.filter(|name| name.parse::<u32>().is_ok()).collect();
    assert_eq!(numbers, ["1", "2", "3"], "bwrap, the starter, the program");

    let key = format!("{}", 0x5a00_0000 + std::process::id());
    assert!(outside(&["memory-make", &key]).found().is_some());
    let (found, found_inside) = (
        outside(&["memory-get", &key]),
        place.inside(&["memory-get", &key]),
    );
    assert!(outside(&["memory-remove", &key]).found().is_some());
    assert!(found.found().is_some());
    found_inside.refused_with(&["ENOENT"]);
}

#[test]
fn proc_says_nothing_about_keys_disks_and_kernel() {
    let Some(place) = Place::new() else { return };
    for name in [
        "cmdline",
        "diskstats",
        "interrupts",
        "iomem",
        "ioports",
        "kallsyms",
        "key-users",
        "keys",
        "modules",
        "partitions",
        "swaps",
    ] {
        let path = format!("/proc/{name}");
        let read = ["read", path.as_str()];
        assert!(outside(&read).found().is_some(), "{path}");
        place.inside(&read).refused_with(&["EACCES"]);
    }
}

/// Names of the user and of the machine, and an environment of the service.
#[test]
fn nothing_names_the_user_or_the_machine() {
    let Some(place) = Place::new() else { return };
    let home = std::env::var("HOME").expect("a home");
    let machine = std::fs::read_to_string("/proc/sys/kernel/hostname").expect("a name");
    let user = home.rsplit('/').next().expect("a name").to_owned();
    for text in [home.as_str(), &user, machine.trim(), "CARGO_MANIFEST_DIR"] {
        let backwards: String = text.chars().rev().collect();
        let search = ["search", backwards.as_str()];
        assert!(outside(&search).0.contains("found in /proc/"), "{search:?}");
        let inside = place.inside(&search);
        assert_eq!(inside.0, "looked at 3 processes\n");
    }
    // That a search inside finds what is there: the first process is `bwrap`.
    let inside = place.inside(&["search", "sgra--"]);
    assert!(inside.0.contains("found in /proc/1/cmdline"), "{inside:?}");
}

#[test]
fn the_environment_has_only_the_path() {
    let Some(place) = Place::new() else { return };
    let outcome = place.run_program("/usr/bin/env", &[]);
    assert_eq!(outcome.output, b"PATH=/usr/bin\n");
}

fn only_the_three_files(tried: &Tried) {
    let files: Vec<_> = tried.found().expect("a list").lines().collect();
    assert_eq!(files.len(), 3, "{files:?}");
    assert!(files[0].starts_with("0 pipe:"), "{files:?}");
    assert!(files[1].starts_with("1 pipe:"), "{files:?}");
    assert!(files[2].starts_with("2 pipe:"), "{files:?}");
}

#[test]
fn no_open_file_of_the_service_gets_in() {
    let Some(place) = Place::new() else { return };
    // As whoever starts the service can leave one open for it.
    let inherited = std::fs::File::open("/etc/passwd").expect("a file");
    let passed_on = || {
        rustix::io::fcntl_setfd(&inherited, rustix::io::FdFlags::empty()).expect("a flag");
    };
    // The services of other tests can mark it again at any moment, so this is
    // tried several times.
    assert!((0..50).any(|_| {
        passed_on();
        outside(&["files", "self"]).0.contains("/etc/passwd")
    }));
    for _ in 0..20 {
        passed_on();
        only_the_three_files(&place.inside(&["files", "self"]));
    }

    // By several services at the same time, so that a file passed to one could
    // get into another.
    thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                let Some(place) = Place::new() else { return };
                for _ in 0..25 {
                    only_the_three_files(&place.inside(&["files", "self"]));
                }
            });
        }
    });
    // `bwrap` itself, as a program could open what it has open.
    let first = place.inside(&["files", "1"]);
    for line in first.found().expect("a list").lines() {
        let (_, target) = line.split_once(' ').expect("a number and a target");
        let known = target == "/dev/null"
            || target.starts_with("pipe:")
            || target.starts_with("socket:")
            || target == "anon_inode:[eventfd]";
        assert!(known, "{line}");
    }
}

#[test]
fn no_further_namespaces_and_no_rights() {
    let Some(place) = Place::new() else { return };
    for name in ["user", "net", "mount"] {
        assert!(outside(&["namespace", name]).found().is_some(), "{name}");
        place
            .inside(&["namespace", name])
            .refused_with(&["ENOSPC", "EPERM"]);
    }
    // Refused outside too. Here it shows that the program is not the
    // administrator of its own sandbox.
    place.inside(&["mount"]).refused_with(&["EPERM"]);

    let status = place.inside(&["read", "/proc/self/status"]);
    let status = status.found().expect("the status");
    for rights in ["CapPrm", "CapEff", "CapBnd", "CapAmb"] {
        assert!(
            status.contains(&format!("{rights}:\t0000000000000000\n")),
            "{status}"
        );
    }
    assert!(status.contains("NoNewPrivs:\t1\n"), "{status}");
    // Not 0, which would be a session outside, with its terminal.
    assert_ne!(place.inside(&["session"]).0, "0\n");
}

#[test]
fn a_c_program_is_built_and_runs() {
    let Some(place) = Place::new() else { return };
    let source = "#include <stdio.h>\nint main(void) { puts(\"built inside\"); }\n";
    std::fs::write(place.work.path().join("a.c"), source).expect("a file");
    let script = "cc -o /tmp/a /work/a.c && /tmp/a";
    let outcome = place.run_program("/bin/sh", &["-c", script]);
    assert_eq!(outcome.output, b"built inside\n");
    assert_eq!(outcome.ended, Ended::Exit(0));
}

#[test]
fn without_a_sandbox_nothing_starts() {
    let Some(place) = Place::new() else { return };
    let mark = place.work.path().join("mark");
    // This path is the same inside and outside, so a program that was started
    // without a sandbox would leave the file.
    let mut order = place.order(text(hostile()), &["create", text(&mark)]);
    let missing = spawner_with(
        Path::new("/nonexistent/bwrap"),
        groups(all_together()).expect("a group"),
    );
    assert!(matches!(missing.start(order.clone()), Err(Error::Missing)));

    // `bwrap` is there and refuses: the folder is missing.
    order.work = place.work.path().join("missing");
    let sandbox = place.spawner.start(order).expect("bwrap starts");
    match sandbox.run(b"", Duration::from_secs(20)) {
        Err(Error::Refused(message)) => assert!(message.starts_with("bwrap: "), "{message}"),
        other => panic!("{other:?}"),
    }

    assert!(!mark.exists());
    assert!(outside(&["create", text(&mark)]).found().is_some());
    assert!(mark.exists());
}

#[test]
fn the_service_finds_out_whether_there_can_be_a_sandbox() {
    let Some(place) = Place::new() else { return };
    let parent = folder();
    let mode = Permissions::from_mode(0o700);
    std::fs::set_permissions(parent.path(), mode).expect("changed");
    let home = Home::new(parent.path()).expect("a folder");
    let says_none = |spawner: &Spawner| {
        let problems = problems_here(spawner, &home);
        problems
            .iter()
            .any(|problem| problem.contains("no sandbox can be made"))
    };
    assert!(!says_none(&place.spawner));
    // One is missing, and one makes no sandbox.
    for bwrap in ["/nonexistent/bwrap", "/usr/bin/false"] {
        let groups = groups(all_together()).expect("a group");
        assert!(
            says_none(&spawner_with(Path::new(bwrap), groups)),
            "{bwrap}"
        );
    }
}

#[test]
fn a_thread_that_ends_does_not_end_a_sandbox() {
    let Some(place) = Place::new() else { return };
    let sandbox = thread::scope(|scope| {
        let thread = scope.spawn(|| place.start(&["later"]));
        thread.join().expect("a sandbox")
    });
    let outcome = sandbox.run(b"", Duration::from_secs(20)).expect("a result");
    assert_eq!(Tried::new("later", &outcome.output).0, "later\n");

    // The danger is real: started by the thread itself, it is killed. The
    // thread waits until the program runs, as `bwrap` begins to follow it only
    // some time after its start.
    let mut child = thread::spawn(|| {
        let mut child = Command::new(BWRAP)
            .args(["--die-with-parent", "--unshare-pid"])
            .args(["--ro-bind", "/usr", "/usr"])
            .args(["--symlink", "usr/lib64", "/lib64"])
            .args(["/usr/bin/sh", "-c", "echo here; exec sleep 20"])
            .stdout(Stdio::piped())
            .spawn()
            .expect("bwrap starts");
        let mut here = [0; 5];
        let stdout = child.stdout.as_mut().expect("its output");
        stdout.read_exact(&mut here).expect("the program runs");
        child
    })
    .join()
    .expect("a child");
    let start = Instant::now();
    let status = child.wait().expect("it ends");
    assert!(!status.success(), "{status}");
    assert!(start.elapsed() < Duration::from_secs(10));
}

/// A child that ignores signals and keeps the output open.
#[test]
fn the_end_ends_all_that_runs_inside() {
    for by_service in [false, true] {
        let Some(place) = Place::new() else { return };
        let mut sandbox = place.start(&["linger"]);
        let (_input, mut stdout, _errors) = sandbox.take_files().expect("the files");
        let mut output = String::new();
        while output.matches("is here").count() < 2 {
            let mut more = [0; 200];
            let size = stdout.read(&mut more).expect("text");
            assert_ne!(size, 0, "it ended by itself: {output}");
            output += &String::from_utf8_lossy(&more[..size]);
        }

        let (say, hear) = mpsc::channel();
        thread::spawn(move || {
            let mut rest = Vec::new();
            stdout.read_to_end(&mut rest).expect("the rest");
            say.send(rest).expect("the test waits");
        });
        thread::sleep(Duration::from_millis(300));
        assert!(hear.try_recv().is_err(), "it ended by itself");
        if by_service {
            drop(place);
        } else {
            sandbox.end().expect("an end");
        }
        // The end of the output: no process has it open any more.
        let rest = hear.recv_timeout(Duration::from_secs(5)).expect("the end");
        assert_eq!(rest, b"");
    }
}
