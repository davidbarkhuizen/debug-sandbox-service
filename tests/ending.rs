//! The end of the service: by `SIGTERM`, and by `SIGKILL`, after which the next
//! one cleans up.

mod common;

use std::collections::BTreeSet;
use std::fs::{self, Permissions};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use common::{PATIENCE, hostile, program, text};
use debug_sandbox_service::sandbox::groups::Limits;
use debug_sandbox_service::sandbox::{Kind, Order};
use debug_sandbox_service::service::{Ending, Service};

const STARTER: &str = env!("CARGO_BIN_EXE_debug-sandbox-service");

/// Only one service can be in the unit of the tests at a time.
static ALONE: Mutex<()> = Mutex::new(());

/// `None` if there can be no sandbox here.
fn alone() -> Option<MutexGuard<'static, ()>> {
    program("bwrap")?;
    program("cc")?;
    drop(common::groups(common::all_together())?);
    Some(ALONE.lock().unwrap_or_else(|broken| broken.into_inner()))
}

fn work_group() -> PathBuf {
    let own = fs::read_to_string("/proc/self/cgroup").expect("the group");
    let own = own.trim_end().strip_prefix("0::/").expect("version 2");
    let own = Path::new("/sys/fs/cgroup").join(own);
    own.parent().expect("the unit").join("work")
}

/// The numbers of all processes in a group and below it.
fn processes_in(group: &Path) -> BTreeSet<String> {
    let members = fs::read_to_string(group.join("cgroup.procs")).unwrap_or_default();
    let mut all: BTreeSet<_> = members.lines().map(str::to_owned).collect();
    for entry in fs::read_dir(group).into_iter().flatten().flatten() {
        if entry.path().is_dir() {
            all.extend(processes_in(&entry.path()));
        }
    }
    all
}

fn is_running(process: &str) -> bool {
    let status = fs::read_to_string(format!("/proc/{process}/status"));
    status.is_ok_and(|status| !status.contains("State:\tZ"))
}

fn names_in(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).expect("the folder");
    entries
        .map(|entry| entry.expect("an entry").file_name())
        .map(|name| name.into_string().expect("UTF-8"))
        .collect()
}

#[track_caller]
fn soon(what: &str, is_so: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_so() {
        assert!(start.elapsed() < PATIENCE, "not soon: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Not a test, but a service with jobs, as a process of its own.
#[test]
#[ignore = "other tests start it"]
fn a_service_with_jobs() {
    let parent = std::env::var_os("PARENT").expect("started by another test");
    let ending = Ending::new().expect("signals");
    let service = Service::start(Path::new(&parent), Path::new(STARTER)).expect("a service");
    let mut folder = service.home.folder().expect("a folder");
    let content = fs::read(hostile()).expect("the program");
    folder.write("hostile", &content).expect("a file");
    let start = |arguments: &[&str]| {
        let order = Order {
            work: folder.path().to_owned(),
            program: "/work/hostile".into(),
            arguments: arguments.iter().map(Into::into).collect(),
            environment: Vec::new(),
            limits: Limits::ONE,
            kind: Kind::Program,
        };
        service.spawner.start(order).expect("a sandbox")
    };
    let jobs = [start(&["linger"]), start(&["sleep"])];
    // Waited for by a thread of its own, as a call will be.
    let waited = start(&["linger"]);
    thread::spawn(move || waited.run(b"", Duration::from_secs(60)));
    // `bwrap` follows the service, and would end with it. This one does not.
    let group = fs::read_dir(work_group())
        .expect("the group")
        .flatten()
        .find(|entry| entry.path().is_dir())
        .expect("the group of a job");
    let mut beside = Command::new(STARTER)
        .arg("enter")
        .arg(group.path())
        .args(["/usr/bin/sleep", "60"])
        .spawn()
        .expect("it starts");

    println!("\nready");
    ending.wait();
    drop(service);
    drop(jobs);
    beside.wait().expect("it ended");
    println!("\nended well");
}

/// Where nobody else can write, as the service wants it.
fn own_folder() -> tempfile::TempDir {
    let folder = common::folder();
    fs::set_permissions(folder.path(), Permissions::from_mode(0o700)).expect("a mode");
    folder
}

/// Returns when the jobs run.
fn service_in(parent: &Path) -> Child {
    let mut service = Command::new(std::env::current_exe().expect("this program"))
        .args(["--exact", "a_service_with_jobs", "--ignored", "--nocapture"])
        .env("PARENT", parent)
        .stdout(Stdio::piped())
        .spawn()
        .expect("it starts");
    let output = BufReader::new(service.stdout.as_mut().expect("the output"));
    let ready = output.lines().any(|line| line.expect("text") == "ready");
    assert!(ready, "the service did not start");
    // For each of the 3 jobs `bwrap` twice, the starter and a program. Two of
    // these have a child. And the process beside them.
    soon("all run", || processes_in(&work_group()).len() == 15);
    service
}

fn send(signal: &str, service: &Child) {
    let status = Command::new("/usr/bin/kill")
        .args([signal, &service.id().to_string()])
        .status();
    assert!(status.expect("kill starts").success());
}

#[test]
fn nothing_is_left_after_a_service_that_was_killed() {
    let Some(_alone) = alone() else { return };
    let parent = own_folder();
    let mut killed = service_in(parent.path());
    let processes = processes_in(&work_group());
    let homes = names_in(parent.path());
    assert_eq!(homes.len(), 1);
    send("-KILL", &killed);
    assert_eq!(killed.wait().expect("it ended").signal(), Some(9));

    // It could not clean up, so the next one has something to do.
    assert!(processes.iter().any(|process| is_running(process)));
    assert!(work_group().exists());
    assert_eq!(names_in(parent.path()), homes);

    let next = Service::start(parent.path(), Path::new(STARTER)).expect("a service");
    assert!(processes_in(&work_group()).is_empty());
    let left: Vec<_> = processes.iter().filter(|one| is_running(one)).collect();
    assert!(left.is_empty(), "{left:?}");
    let now = names_in(parent.path());
    assert!(now.len() == 1 && now != homes, "{now:?}");
    drop(next);
    assert!(names_in(parent.path()).is_empty() && !work_group().exists());
}

#[test]
fn a_service_that_is_told_to_end_leaves_nothing() {
    let Some(_alone) = alone() else { return };
    for signal in ["-TERM", "-INT"] {
        let parent = own_folder();
        let mut service = service_in(parent.path());
        let processes = processes_in(&work_group());
        let start = Instant::now();
        send(signal, &service);
        assert!(service.wait().expect("it ended").success(), "{signal}");
        assert!(start.elapsed() < Duration::from_secs(5));
        let left: Vec<_> = processes.iter().filter(|one| is_running(one)).collect();
        assert!(left.is_empty(), "{signal}: {left:?}");
        assert!(names_in(parent.path()).is_empty() && !work_group().exists());
    }
}

/// The real program, by its command.
#[test]
fn serve_runs_until_it_is_told_to_end() {
    let Some(_alone) = alone() else { return };
    let own = own_folder();
    for folder in [None, Some(own.path())] {
        serve_in(folder);
    }
}

fn serve_in(folder: Option<&Path>) {
    let parent = folder.unwrap_or(Path::new("/var/tmp"));
    let prefix = format!("{}/debug-sandbox-service-", text(parent));
    let runtime = tempfile::tempdir().expect("a folder");
    let mut service = Command::new(STARTER)
        .args(["serve", "--port", "0"])
        // In the unit of the system, that of this test is the port.
        .stdin(Stdio::null())
        // Not where clients of this computer look for servers.
        .env("XDG_RUNTIME_DIR", runtime.path())
        .env_remove("RUNTIME_DIRECTORY")
        .env_remove("CACHE_DIRECTORY")
        .envs(folder.map(|folder| ("CACHE_DIRECTORY", folder)))
        .spawn()
        .expect("it starts");
    // This group is made last but for the folder.
    let limit = work_group().join("memory.max");
    soon("it runs", || {
        fs::read_to_string(&limit).is_ok_and(|limit| limit != "max\n")
    });
    thread::sleep(Duration::from_millis(300));
    assert!(
        service.try_wait().expect("a status").is_none(),
        "it goes on"
    );
    let open = fs::read_dir(format!("/proc/{}/fd", service.id())).expect("its files");
    let homes: BTreeSet<_> = open
        .flatten()
        .filter_map(|file| fs::read_link(file.path()).ok())
        .filter(|path| text(path).starts_with(&prefix))
        .collect();
    assert_eq!(homes.len(), 1, "its folder");

    send("-TERM", &service);
    assert!(service.wait().expect("it ended").success());
    assert!(!work_group().exists());
    assert!(!homes.iter().any(|home| home.exists()));
}
