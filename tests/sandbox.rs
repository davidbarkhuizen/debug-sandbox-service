//! The sandbox against a hostile program: `tests/programs/hostile.c`.
//!
//! **A test that passes because its program never ran proves nothing.** So
//! [`Tried`] exists only if the program said that it ran, and each try is made
//! outside the sandbox too, where it has to work. Where it cannot work there
//! either, the test says what stands in its place.

mod common;

use std::io::Read;
use std::net::TcpListener;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixListener};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::{Duration, Instant};

use debug_sandbox_service::sandbox::{BWRAP, Error, Order, Sandbox, Spawner};
use tempfile::TempDir;

const PATIENCE: Duration = Duration::from_secs(20);

/// What came of one try.
#[derive(Debug)]
struct Tried(String);

impl Tried {
    fn new(what: &str, output: &str) -> Tried {
        let rest = output.strip_prefix(&format!("RAN {what}\n"));
        Tried(
            rest.unwrap_or_else(|| panic!("{what} did not run: {output:?}"))
                .to_owned(),
        )
    }

    /// What was found, if the try succeeded.
    fn found(&self) -> Option<&str> {
        self.0.strip_prefix("ok\n")
    }

    #[track_caller]
    fn refused_with(&self, errors: &[&str]) {
        let error = self.0.strip_prefix("error ").map(str::trim_end);
        let error = error.unwrap_or_else(|| panic!("it was not refused: {:?}", self.0));
        assert!(
            errors.contains(&error),
            "refused with {error}, not {errors:?}"
        );
    }
}

/// The hostile program, made once.
fn hostile() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let program = Path::new(env!("CARGO_TARGET_TMPDIR")).join("hostile");
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs/hostile.c");
        let status = Command::new("/usr/bin/cc")
            .args(["-Wall", "-Wextra", "-Werror", "-o"])
            .args([&program, &source])
            .status()
            .expect("cc starts");
        assert!(status.success());
        program
    })
}

/// A build folder with the hostile program in it, and a service.
struct Place {
    spawner: Spawner,
    work: TempDir,
}

impl Place {
    /// `None` if this machine has no `bwrap` or `cc`.
    fn new() -> Option<Place> {
        common::program("bwrap")?;
        common::program("cc")?;
        let work = folder();
        std::fs::copy(hostile(), work.path().join("hostile")).expect("a copy");
        let spawner = Spawner::new(Path::new(BWRAP)).expect("a thread");
        Some(Place { spawner, work })
    }

    fn order(&self, program: &str, arguments: &[&str]) -> Order {
        Order {
            work: self.work.path().to_owned(),
            program: program.into(),
            arguments: arguments.iter().map(Into::into).collect(),
        }
    }

    fn start(&self, arguments: &[&str]) -> Sandbox {
        let order = self.order("/work/hostile", arguments);
        self.spawner.start(order).expect("a sandbox")
    }

    fn inside(&self, arguments: &[&str]) -> Tried {
        Tried::new(arguments[0], &finish(&mut self.start(arguments)))
    }
}

/// Not in the home, whose name could be read in the sandbox.
fn folder() -> TempDir {
    tempfile::Builder::new()
        .prefix("sandbox-test-")
        .tempdir_in("/var/tmp")
        .expect("a folder")
}

fn outside(arguments: &[&str]) -> Tried {
    let output = Command::new(hostile())
        .args(arguments)
        .output()
        .expect("the program starts");
    Tried::new(arguments[0], &String::from_utf8_lossy(&output.stdout))
}

/// Waits for the end, and gives all that was written.
fn finish(sandbox: &mut Sandbox) -> String {
    let (stdout, stderr) = sandbox.take_output().expect("the output");
    let errors = thread::spawn(move || read(stderr));
    let output = thread::spawn(move || read(stdout));
    wait(sandbox);
    let errors = errors.join().expect("the messages");
    print!("{errors}");
    output.join().expect("the output") + &errors
}

fn read(from: impl Read) -> String {
    let mut bytes = Vec::new();
    from.take(1_000_000).read_to_end(&mut bytes).expect("text");
    String::from_utf8_lossy(&bytes).into_owned()
}

fn wait(sandbox: &mut Sandbox) {
    let start = Instant::now();
    while sandbox.ended().expect("the state").is_none() {
        assert!(start.elapsed() < PATIENCE, "the sandbox does not end");
        thread::sleep(Duration::from_millis(5));
    }
}

fn is_over_soon(sandbox: &mut Sandbox) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        if sandbox.ended().expect("the state").is_some() {
            return true;
        }
        thread::sleep(Duration::from_millis(5));
    }
    false
}

fn text(path: &Path) -> &str {
    path.to_str().expect("a path in UTF-8")
}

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
    assert_eq!(list("/"), "bin dev etc lib lib64 proc tmp usr work");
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
    assert_eq!(numbers, ["1", "2"], "bwrap and the program");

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
fn the_keys_of_the_account_cannot_be_listed() {
    let Some(place) = Place::new() else { return };
    let read = ["read", "/proc/keys"];
    assert!(outside(&read).found().is_some());
    place.inside(&read).refused_with(&["EACCES"]);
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
        assert_eq!(inside.0, "looked at 2 processes\n");
    }
    // That a search inside finds what is there: the first process is `bwrap`.
    let inside = place.inside(&["search", "sgra--"]);
    assert!(inside.0.contains("found in /proc/1/cmdline"), "{inside:?}");
}

#[test]
fn the_environment_has_only_the_path() {
    let Some(place) = Place::new() else { return };
    let order = place.order("/usr/bin/env", &[]);
    let output = finish(&mut place.spawner.start(order).expect("a sandbox"));
    let mut lines: Vec<_> = output.lines().collect();
    lines.sort_unstable();
    // `bwrap` sets PWD itself. The starter will take it away.
    assert_eq!(lines, ["PATH=/usr/bin", "PWD=/tmp"]);
}

fn only_the_three_files(tried: &Tried) {
    let files: Vec<_> = tried.found().expect("a list").lines().collect();
    assert_eq!(files.len(), 3, "{files:?}");
    assert_eq!(files[0], "0 /dev/null");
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
    let order = place.order("/bin/sh", &["-c", script]);
    let output = finish(&mut place.spawner.start(order).expect("a sandbox"));
    assert_eq!(output, "built inside\n");
}

#[test]
fn without_a_sandbox_nothing_starts() {
    let Some(place) = Place::new() else { return };
    let mark = place.work.path().join("mark");
    // This path is the same inside and outside, so a program that was started
    // without a sandbox would leave the file.
    let mut order = place.order(text(hostile()), &["create", text(&mark)]);
    let missing = Spawner::new(Path::new("/nonexistent/bwrap")).expect("a thread");
    assert!(matches!(missing.start(order.clone()), Err(Error::Missing)));

    // `bwrap` is there and refuses: the folder is missing.
    order.work = place.work.path().join("missing");
    let output = finish(&mut place.spawner.start(order).expect("bwrap starts"));
    assert!(output.starts_with("bwrap: "), "{output}");

    assert!(!mark.exists());
    assert!(outside(&["create", text(&mark)]).found().is_some());
    assert!(mark.exists());
}

#[test]
fn a_thread_that_ends_does_not_end_a_sandbox() {
    let Some(place) = Place::new() else { return };
    let mut sandbox = thread::scope(|scope| {
        let thread = scope.spawn(|| place.start(&["later"]));
        thread.join().expect("a sandbox")
    });
    assert_eq!(Tried::new("later", &finish(&mut sandbox)).0, "later\n");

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
        let (mut stdout, _stderr) = sandbox.take_output().expect("the output");
        let mut output = String::new();
        while output.matches("is here").count() < 2 {
            let mut more = [0; 200];
            let size = stdout.read(&mut more).expect("text");
            assert_ne!(size, 0, "it ended by itself: {output}");
            output += &String::from_utf8_lossy(&more[..size]);
        }
        assert!(sandbox.ended().expect("the state").is_none());

        let start = Instant::now();
        if by_service {
            drop(place);
            assert!(is_over_soon(&mut sandbox));
        } else {
            sandbox.end().expect("an end");
        }
        // The end of the output: no process has it open any more.
        assert_eq!(read(stdout), "");
        assert!(start.elapsed() < Duration::from_secs(10));
    }
}
