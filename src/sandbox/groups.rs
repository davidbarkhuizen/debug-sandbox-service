//! Control groups: limits for all processes of a sandbox together, and for all
//! sandboxes together. They are also how all of them are ended at once.
//!
//! ```text
//! the unit
//! ├─ service      the service itself. systemd makes this group
//! └─ work         limits for all together
//!    └─ …         one for each sandbox
//! ```
//!
//! systemd has to hand the unit's group to the service (`Delegate=yes`), and has
//! to start the service in a group below it (`DelegateSubgroup=`). Without that,
//! nothing starts. **A limit that cannot be written is an error,** as is one
//! that the kernel does not give back as it was written.

use std::fs;
use std::io::{self, ErrorKind};
use std::num::NonZero;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use rustix::param::page_size;

const ROOT: &str = "/sys/fs/cgroup";
const CONTROLLERS: [&str; 3] = ["cpu", "memory", "pids"];

/// What the processor time is counted by, in microseconds.
const PERIOD: u64 = 100_000;

/// How long an end is waited for.
const PATIENCE: Duration = Duration::from_secs(2);

/// Limits for all processes of a group together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// In bytes. What is written to folders in memory counts too. There is no
    /// swap beside it.
    pub memory: u64,
    /// In hundredths of a processor: 200 is two of them.
    pub processor: u64,
    /// Processes and threads. `None` for no limit but those of the groups below.
    pub processes: Option<u64>,
}

impl Limits {
    /// For one sandbox.
    pub const ONE: Limits = Limits {
        memory: 512_000_000,
        processor: 200,
        // `bwrap` has two, and the starter is one.
        processes: Some(64 + 3),
    };

    /// For all together: three quarters of this machine.
    pub fn of_machine() -> io::Result<Limits> {
        let about = fs::read_to_string("/proc/meminfo")?;
        let total = about
            .lines()
            .find_map(|line| line.strip_prefix("MemTotal:"))
            .and_then(|rest| rest.trim().strip_suffix(" kB"))
            .and_then(|number| number.parse::<u64>().ok())
            .ok_or(ErrorKind::InvalidData)?;
        let processors = thread::available_parallelism().map_or(1, NonZero::get) as u64;
        Ok(Limits {
            memory: total * 1024 / 4 * 3,
            processor: processors * 75,
            processes: None,
        })
    }
}

/// The group for all sandboxes of a service. What is in it ends when this is
/// dropped.
#[derive(Debug)]
pub struct Groups {
    work: PathBuf,
    next: AtomicU64,
}

impl Groups {
    /// `name` is that of the group: `work`. One that an earlier service left is
    /// ended and deleted.
    pub fn new(name: &str, limits: Limits) -> io::Result<Groups> {
        let own = own_group()?;
        let unit = delegated(&own)?;
        // Nobody else makes groups in the group of the unit.
        let work = unit.join(name);
        if work.exists() {
            end(&work)?;
        }

        enable(unit)?;
        // The default is 100, so the service gets its turn before all that runs.
        write(&own, "cpu.weight", "1000")?;
        fs::create_dir(&work)?;
        let groups = Groups {
            work,
            next: AtomicU64::new(0),
        };
        set(&groups.work, limits)?;
        enable(&groups.work)?;
        Ok(groups)
    }

    pub fn path(&self) -> &Path {
        &self.work
    }

    /// An empty group with these limits.
    pub fn group(&self, limits: Limits) -> io::Result<Group> {
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let path = self.work.join(number.to_string());
        fs::create_dir(&path)?;
        let group = Group { path };
        // If this fails, the group is deleted again: it is dropped.
        set(&group.path, limits)?;
        Ok(group)
    }
}

impl Drop for Groups {
    fn drop(&mut self) {
        // What stays is ended by systemd with the unit, or by the next service.
        let _ = end(&self.work);
    }
}

/// The group of one sandbox. It is deleted when this is dropped, if it is empty.
#[derive(Debug)]
pub struct Group {
    path: PathBuf,
}

impl Group {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Ends all that is in the group, and deletes it if nothing is left. Does
    /// not wait. Once this has said `true`, nothing can come into the group any
    /// more.
    pub fn try_end(&self) -> bool {
        // No process can get away by starting others meanwhile. It fails only if
        // the group is gone, or if there is no such file, and then it stays.
        let _ = write(&self.path, "cgroup.kill", "1");
        delete(&self.path).is_ok()
    }

    /// Whether something was ended as there was no more memory.
    pub fn memory_was_used_up(&self) -> bool {
        self.has_event("memory.events", "oom_kill")
    }

    /// Whether a process or thread could not be started, as there were too many.
    pub fn processes_were_used_up(&self) -> bool {
        self.has_event("pids.events", "max")
    }

    fn has_event(&self, file: &str, name: &str) -> bool {
        fs::read_to_string(self.path.join(file))
            .ok()
            .and_then(|events| count(&events, name))
            .is_some_and(|times| times > 0)
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        // Mostly it is gone already. What stays is deleted with all others.
        let _ = fs::remove_dir(&self.path);
    }
}

/// Puts this process into a group.
pub fn enter(group: &Path) -> io::Result<()> {
    write(group, "cgroup.procs", "0")
}

/// The group in which this process is.
fn own_group() -> io::Result<PathBuf> {
    let groups = fs::read_to_string("/proc/self/cgroup")?;
    // Of version 2. Of others, there can be more lines.
    let path = groups
        .lines()
        .find_map(|line| line.strip_prefix("0::/"))
        .ok_or_else(|| problem("there are no control groups of version 2"))?;
    Ok(Path::new(ROOT).join(path))
}

/// The group of the unit, if systemd handed it to this service. By mistake, this
/// could otherwise set limits for other programs of the user.
fn delegated(own: &Path) -> io::Result<&Path> {
    let is_unit = |path: &Path| {
        path.extension()
            .is_some_and(|kind| ["service", "scope"].iter().any(|unit| kind == *unit))
    };
    // systemd makes a group below that of a unit only if it is delegated.
    let unit = own
        .parent()
        .filter(|unit| is_unit(unit) && own.extension().is_none())
        .ok_or_else(|| problem("the unit has no Delegate=yes and DelegateSubgroup="))?;
    let found = fs::read_to_string(unit.join("cgroup.controllers"))?;
    let missing = CONTROLLERS
        .iter()
        .find(|name| !found.split_whitespace().any(|one| one == **name));
    match missing {
        None => Ok(unit),
        Some(name) => Err(problem(&format!("the unit cannot limit {name}"))),
    }
}

fn problem(text: &str) -> io::Error {
    io::Error::other(text.to_owned())
}

/// Lets the groups below this one have limits.
fn enable(group: &Path) -> io::Result<()> {
    let all: Vec<_> = CONTROLLERS.iter().map(|name| format!("+{name}")).collect();
    write(group, "cgroup.subtree_control", &all.join(" "))
}

fn set(group: &Path, limits: Limits) -> io::Result<()> {
    // The kernel counts memory in pages, and rounds down.
    let page = page_size() as u64;
    let memory = limits.memory / page * page;
    let processes = limits
        .processes
        .map_or("max".into(), |most| most.to_string());
    for (name, value) in [
        ("memory.max", memory.to_string()),
        // Otherwise a program goes on into it, and slows down the machine.
        ("memory.swap.max", "0".into()),
        (
            "cpu.max",
            format!("{} {PERIOD}", limits.processor * PERIOD / 100),
        ),
        ("pids.max", processes),
    ] {
        write(group, name, &value)?;
        let now = fs::read_to_string(group.join(name))?;
        if now.trim_end() != value {
            return Err(problem(&format!("{name} is not {value}")));
        }
    }
    Ok(())
}

fn write(group: &Path, name: &str, value: &str) -> io::Result<()> {
    // `fs::write` would make the file if it is missing, and say that all is well.
    let path = group.join(name);
    let file = fs::File::options().write(true).open(&path);
    file.and_then(|mut file| io::Write::write_all(&mut file, value.as_bytes()))
        .map_err(|error| io::Error::new(error.kind(), format!("{name}: {error}")))
}

/// A number of a file such as `memory.events`.
fn count(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let (key, number) = line.split_once(' ')?;
        (key == name).then(|| number.parse().ok())?
    })
}

/// Deletes a group. This fails as long as something is in it, or below it. One
/// that is gone already is fine.
fn delete(group: &Path) -> io::Result<()> {
    let is_gone = |error: &io::Error| error.kind() == ErrorKind::NotFound;
    // The kernel also deletes a group whose last processes are still ending, so
    // that says too little.
    match fs::read_to_string(group.join("cgroup.events")) {
        Ok(events) if count(&events, "populated") == Some(0) => {}
        Ok(_) => return Err(ErrorKind::ResourceBusy.into()),
        Err(error) if is_gone(&error) && !group.exists() => return Ok(()),
        Err(error) => return Err(error),
    }
    match fs::remove_dir(group) {
        Err(error) if !is_gone(&error) => Err(error),
        _ => Ok(()),
    }
}

/// Deletes a group and all below it.
fn delete_all(group: &Path) -> io::Result<()> {
    for entry in fs::read_dir(group)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            delete_all(&entry.path())?;
        }
    }
    delete(group)
}

/// Ends all that is in a group and in those below it, and deletes them.
fn end(work: &Path) -> io::Result<()> {
    let start = Instant::now();
    loop {
        write(work, "cgroup.kill", "1")?;
        match delete_all(work) {
            Ok(()) => return Ok(()),
            Err(error) if start.elapsed() > PATIENCE => return Err(error),
            Err(_) => {}
        }
        thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_group_below_that_of_a_unit_is_taken() {
        for path in [
            "/sys/fs/cgroup",
            "/sys/fs/cgroup/user.slice",
            "/sys/fs/cgroup/user.slice/user-1.slice/session-1.scope",
            "/sys/fs/cgroup/user.slice/user@1.service/init.scope",
            "/sys/fs/cgroup/user.slice/user@1.service/app.slice/a.service",
            "/sys/fs/cgroup/user.slice/user@1.service/app.slice",
            "/sys/fs/cgroup/a/b",
        ] {
            let error = delegated(Path::new(path)).expect_err(path);
            assert!(
                error.to_string().contains("Delegate=yes"),
                "{path}: {error}"
            );
        }
    }

    /// Ordinary files, as the kernel's always take what is right.
    #[test]
    fn a_limit_that_does_not_hold_is_an_error() {
        let folder = tempfile::tempdir().expect("a folder");
        let names = ["memory.max", "memory.swap.max", "cpu.max", "pids.max"];
        for missing in names {
            for name in names {
                fs::write(folder.path().join(name), "").expect("a file");
            }
            set(folder.path(), Limits::ONE).expect("all can be written");

            let path = folder.path().join(missing);
            fs::remove_file(&path).expect("the file");
            let error = set(folder.path(), Limits::ONE).expect_err(missing);
            assert!(error.to_string().starts_with(missing), "{error}");

            // It takes all, and remembers nothing.
            std::os::unix::fs::symlink("/dev/null", &path).expect("a link");
            let error = set(folder.path(), Limits::ONE).expect_err(missing);
            assert!(error.to_string().starts_with(missing), "{error}");
            fs::remove_file(&path).expect("the link");
        }
    }

    #[test]
    fn numbers_are_found_by_their_whole_name() {
        let events = "low 0\noom 3\noom_kill 2\noom_group_kill 1\n";
        assert_eq!(count(events, "oom_kill"), Some(2));
        assert_eq!(count(events, "oom_"), None);
        assert_eq!(count("", "oom"), None);
    }

    #[test]
    fn all_together_get_three_quarters() {
        let limits = Limits::of_machine().expect("the machine");
        assert!(limits.memory > 500_000_000 && limits.processor >= 75);
    }
}
