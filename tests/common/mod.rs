//! What several tests need. Not each of them needs all of it.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use debug_sandbox_service::sandbox::groups::{Groups, Limits};
use debug_sandbox_service::sandbox::{BWRAP, Kind, Order, Outcome, Sandbox, Spawner};
use tempfile::TempDir;

/// For programs that end by themselves.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// The path of a program of the system. If it is missing, the test fails in
/// CI. Elsewhere this says so and gives `None`, and the test ends there.
pub fn program(name: &str) -> Option<PathBuf> {
    let path = PathBuf::from("/usr/bin").join(name);
    if path.exists() {
        return Some(path);
    }
    assert!(std::env::var_os("CI").is_none(), "{name} is not installed");
    eprintln!("SKIPPED: {name} is not installed");
    None
}

/// Whether Python has a package of the system. If not, it is as with [`program`].
pub fn package(name: &str) -> bool {
    let is_there = Path::new("/usr/lib/python3/dist-packages")
        .join(name)
        .exists();
    if !is_there {
        assert!(std::env::var_os("CI").is_none(), "{name} is not installed");
        eprintln!("SKIPPED: Python has no {name}");
    }
    is_there
}

/// Tries of the hostile program that take all they can get of memory,
/// processes, processors or room.
const FLOODS: [&str; 10] = [
    "bomb",
    "children",
    "eat",
    "eat-together",
    "flood",
    "grow",
    "noise",
    "noise-both",
    "room",
    "spin",
];

/// Whether tests may do that. If a limit does not hold, they can bring a machine
/// down. So they run only with `FLOODS=1`, which CI sets. A test that gets
/// `false` ends there.
pub fn floods() -> bool {
    let may = std::env::var_os("FLOODS").is_some_and(|value| value == "1");
    if !may {
        assert!(std::env::var_os("CI").is_none(), "CI has to set FLOODS=1");
        eprintln!("SKIPPED: this could bring the machine down. It needs FLOODS=1");
    }
    may
}

/// For a test that forgot to ask.
#[track_caller]
pub fn check(arguments: &[&str]) {
    let is_one = arguments.first().is_some_and(|what| FLOODS.contains(what));
    assert!(!is_one || floods(), "{arguments:?} needs floods()");
}

/// What came of one try of `tests/programs/hostile.c`.
#[derive(Debug)]
pub struct Tried(pub String);

impl Tried {
    #[track_caller]
    pub fn new(what: &str, output: &[u8]) -> Tried {
        let output = String::from_utf8_lossy(output);
        let rest = output.strip_prefix(&format!("RAN {what}\n"));
        Tried(
            rest.unwrap_or_else(|| panic!("{what} did not run: {output:?}"))
                .to_owned(),
        )
    }

    /// What was found, if the try succeeded.
    pub fn found(&self) -> Option<&str> {
        self.0.strip_prefix("ok\n")
    }

    #[track_caller]
    pub fn refused_with(&self, errors: &[&str]) {
        let error = self.0.strip_prefix("error ").map(str::trim_end);
        let error = error.unwrap_or_else(|| panic!("it was not refused: {:?}", self.0));
        assert!(
            errors.contains(&error),
            "refused with {error}, not {errors:?}"
        );
    }
}

/// The hostile program, made once for each file of tests.
pub fn hostile() -> &'static Path {
    static PROGRAM: OnceLock<PathBuf> = OnceLock::new();
    PROGRAM.get_or_init(|| {
        let name = format!("hostile-{}", env!("CARGO_CRATE_NAME"));
        let program = Path::new(env!("CARGO_TARGET_TMPDIR")).join(name);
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
pub struct Place {
    pub spawner: Spawner,
    pub work: TempDir,
    /// The control group of this service.
    pub group: PathBuf,
}

impl Place {
    /// `None` if this machine has no `bwrap` or `cc`, or if the tests were not
    /// started by `tests/run.sh`.
    pub fn new() -> Option<Place> {
        Place::with(all_together())
    }

    /// With limits for all sandboxes together.
    pub fn with(limits: Limits) -> Option<Place> {
        program("bwrap")?;
        program("cc")?;
        let groups = groups(limits)?;
        let group = groups.path().to_owned();
        let spawner = spawner_with(Path::new(BWRAP), groups);
        let work = folder();
        std::fs::copy(hostile(), work.path().join("hostile")).expect("a copy");
        Some(Place {
            spawner,
            work,
            group,
        })
    }

    pub fn order(&self, program: &str, arguments: &[&str]) -> Order {
        check(arguments);
        Order {
            work: self.work.path().to_owned(),
            program: program.into(),
            arguments: arguments.iter().map(Into::into).collect(),
            environment: Vec::new(),
            limits: Limits::ONE,
            kind: Kind::Program,
        }
    }

    /// Starts the hostile program.
    pub fn start(&self, arguments: &[&str]) -> Sandbox {
        let order = self.order("/work/hostile", arguments);
        self.spawner.start(order).expect("a sandbox")
    }

    pub fn run_program(&self, program: &str, arguments: &[&str]) -> Outcome {
        let order = self.order(program, arguments);
        let sandbox = self.spawner.start(order).expect("a sandbox");
        sandbox.run(b"", PATIENCE).expect("a result")
    }

    /// Runs the hostile program to its end.
    pub fn run(&self, arguments: &[&str]) -> Outcome {
        self.run_program("/work/hostile", arguments)
    }

    #[track_caller]
    pub fn inside(&self, arguments: &[&str]) -> Tried {
        Tried::new(arguments[0], &self.run(arguments).output)
    }
}

/// As much as the machine has: the tests have small limits for single sandboxes.
pub fn all_together() -> Limits {
    Limits::of_machine().expect("the machine")
}

pub fn spawner_with(bwrap: &Path, groups: Groups) -> Spawner {
    let starter = Path::new(env!("CARGO_BIN_EXE_debug-sandbox-service"));
    Spawner::new(bwrap, starter, groups).expect("a thread")
}

/// A group for one test. Only `tests/run.sh` and CI start the tests so that
/// there can be one.
pub fn groups(limits: Limits) -> Option<Groups> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    match Groups::new(&format!("test-{number}"), limits) {
        Ok(groups) => Some(groups),
        Err(error) => {
            assert!(std::env::var_os("NEEDS_GROUPS").is_none(), "{error}");
            eprintln!("SKIPPED: use tests/run.sh, as {error}");
            None
        }
    }
}

/// Not in the home, whose name could be read in the sandbox.
pub fn folder() -> TempDir {
    tempfile::Builder::new()
        .prefix("sandbox-test-")
        .tempdir_in("/var/tmp")
        .expect("a folder")
}

pub fn outside(arguments: &[&str]) -> Tried {
    check(arguments);
    let output = Command::new(hostile())
        .args(arguments)
        .output()
        .expect("the program starts");
    Tried::new(arguments[0], &output.stdout)
}

pub fn text(path: &Path) -> &str {
    path.to_str().expect("a path in UTF-8")
}
