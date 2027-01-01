//! What several tests need. Not each of them needs all of it.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

use debug_sandbox_service::sandbox::{BWRAP, Order, Outcome, Sandbox, Spawner};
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
}

impl Place {
    /// `None` if this machine has no `bwrap` or `cc`.
    pub fn new() -> Option<Place> {
        program("bwrap")?;
        program("cc")?;
        let work = folder();
        std::fs::copy(hostile(), work.path().join("hostile")).expect("a copy");
        let spawner = spawner_with(Path::new(BWRAP));
        Some(Place { spawner, work })
    }

    pub fn order(&self, program: &str, arguments: &[&str]) -> Order {
        Order {
            work: self.work.path().to_owned(),
            program: program.into(),
            arguments: arguments.iter().map(Into::into).collect(),
            environment: Vec::new(),
            build: None,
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

pub fn spawner_with(bwrap: &Path) -> Spawner {
    let starter = Path::new(env!("CARGO_BIN_EXE_debug-sandbox-service"));
    Spawner::new(bwrap, starter).expect("a thread")
}

/// Not in the home, whose name could be read in the sandbox.
pub fn folder() -> TempDir {
    tempfile::Builder::new()
        .prefix("sandbox-test-")
        .tempdir_in("/var/tmp")
        .expect("a folder")
}

pub fn outside(arguments: &[&str]) -> Tried {
    let output = Command::new(hostile())
        .args(arguments)
        .output()
        .expect("the program starts");
    Tried::new(arguments[0], &output.stdout)
}

pub fn text(path: &Path) -> &str {
    path.to_str().expect("a path in UTF-8")
}
