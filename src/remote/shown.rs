//! The file by which the clients here find a service on another machine.
//!
//! Other programs can write the same file: a service on this machine, or one that
//! connects by other means. Theirs is never replaced or deleted. So that this also
//! holds after a kill, the file has a second name here as long as it is ours, a hard
//! link. The next start compares the two.

use std::fs::File;
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::path::Path;

use rustix::fs::{
    AtFlags, FlockOperation, Mode, OFlags, flock, linkat, openat2, renameat, statat, unlinkat,
};
use rustix::io::Errno;

use crate::clients::folder_of_user;
use crate::files::{INSIDE, create};
use crate::tools::table::NAME;

/// Clients pass over these names, as they do not end in `.json`. The file that
/// counts is at one of the two, and the next one is made at the other.
const OWN: [&str; 2] = [
    ".debug-sandbox-service.connect-1",
    ".debug-sandbox-service.connect-2",
];
const PLACING: &str = ".debug-sandbox-service.connect-placing";

/// It stays when `connect` has ended: deleting it could give two of them a lock.
const LOCK: &str = ".debug-sandbox-service.connect-lock";

/// The file is deleted when this is dropped.
#[derive(Debug)]
pub struct Shown {
    folder: OwnedFd,
    name: String,
    /// Which of [`OWN`] is free.
    next: usize,
    /// Linux gives it back also if this process is killed.
    lock: OwnedFd,
}

impl Shown {
    /// Deletes what an earlier one left that was killed. An error if another one
    /// runs: both would have the same port and the same file.
    pub fn new(runtime: &Path) -> io::Result<Shown> {
        let folder = folder_of_user(runtime)?;
        let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::CLOEXEC;
        let lock = openat2(&folder, LOCK, flags, Mode::RUSR | Mode::WUSR, INSIDE)?;
        flock(&lock, FlockOperation::NonBlockingLockExclusive).map_err(|error| match error {
            Errno::WOULDBLOCK => io::Error::other("another connect is running"),
            error => error.into(),
        })?;
        let shown = Shown {
            folder,
            name: format!("{NAME}.json"),
            next: 0,
            lock,
        };
        shown.delete()?;
        Ok(shown)
    }

    /// Whether the file is there, and is the one that was put last.
    pub fn is_there(&self) -> bool {
        let id = |name: &str| {
            let about = statat(&self.folder, name, AtFlags::SYMLINK_NOFOLLOW).ok()?;
            Some((about.st_dev, about.st_ino))
        };
        let file = id(&self.name);
        // While both have a name, no other file can have the same number.
        file.is_some() && OWN.iter().any(|own| id(own) == file)
    }

    /// Puts a file with this content there in one step. Returns `false` if there is
    /// one of another program, which then stays.
    pub fn put(&mut self, content: &[u8]) -> io::Result<bool> {
        let (new, old) = (OWN[self.next], OWN[1 - self.next]);
        self.remove(new)?;
        let file = create(&self.folder, new, Mode::RUSR | Mode::WUSR)?;
        File::from(file).write_all(content)?;
        if self.is_there() {
            self.remove(PLACING)?;
            self.link(new, PLACING)?;
            renameat(&self.folder, PLACING, &self.folder, &self.name)?;
        } else {
            // This never replaces one.
            match self.link(new, &self.name) {
                Ok(()) => {}
                Err(Errno::EXIST) => {
                    self.remove(new)?;
                    return Ok(false);
                }
                Err(error) => return Err(error.into()),
            }
        }
        self.remove(old)?;
        self.next = 1 - self.next;
        Ok(true)
    }

    /// Deletes the file if it is ours, and all that belongs to it.
    pub fn delete(&self) -> io::Result<()> {
        if self.is_there() {
            self.remove(&self.name)?;
        }
        for name in [PLACING, OWN[0], OWN[1]] {
            self.remove(name)?;
        }
        Ok(())
    }

    fn link(&self, from: &str, to: &str) -> Result<(), Errno> {
        linkat(&self.folder, from, &self.folder, to, AtFlags::empty())
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        match unlinkat(&self.folder, name, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => Ok(()),
            Err(error) => Err(error.into()),
        }
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        // What stays is deleted at the next start.
        let _ = self.delete();
        // By name, as a process that is just being started has a copy of the file.
        let _ = flock(&self.lock, FlockOperation::Unlock);
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use tempfile::TempDir;

    use super::*;

    fn place() -> (TempDir, PathBuf) {
        let runtime = tempfile::tempdir().expect("a folder");
        let file = runtime.path().join(format!("tool-servers/{NAME}.json"));
        (runtime, file)
    }

    fn names(file: &Path) -> Vec<String> {
        let folder = fs::read_dir(file.parent().expect("a folder")).expect("a folder");
        let names = folder.flatten().map(|entry| entry.file_name());
        let mut names: Vec<_> = names
            .map(|name| name.into_string().expect("text"))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_file_comes_changes_and_goes() {
        let (runtime, file) = place();
        let mut shown = Shown::new(runtime.path()).expect("a place");
        for content in ["one", "two", "three"] {
            assert!(shown.put(content.as_bytes()).expect("put"));
            assert!(shown.is_there());
            assert_eq!(fs::read_to_string(&file).expect("the file"), content);
            let mode = fs::metadata(&file).expect("the file").permissions().mode();
            assert_eq!(mode & 0o7777, 0o600);
            // The lock, one further name, and the file.
            assert_eq!(names(&file).len(), 3);
        }
        shown.delete().expect("deleted");
        assert!(!file.exists() && !shown.is_there());
        assert!(shown.put(b"four").expect("put"));
        drop(shown);
        assert_eq!(names(&file), [LOCK]);
    }

    #[test]
    fn there_is_only_one() {
        let (runtime, _) = place();
        let first = Shown::new(runtime.path()).expect("a place");
        let error = Shown::new(runtime.path()).expect_err("a second one");
        assert_eq!(error.to_string(), "another connect is running");
        drop(first);
        Shown::new(runtime.path()).expect("a place");
    }

    #[test]
    fn a_file_of_another_program_stays() {
        let (runtime, file) = place();
        let mut shown = Shown::new(runtime.path()).expect("a place");
        // Before ours, and then in its place, with the same content.
        fs::write(&file, "theirs").expect("a file");
        assert!(!shown.put(b"ours").expect("refused"));
        shown.delete().expect("deleted");
        assert_eq!(fs::read_to_string(&file).expect("the file"), "theirs");
        fs::remove_file(&file).expect("deleted");
        assert!(shown.put(b"ours").expect("put"));
        let other = runtime.path().join("other");
        fs::write(&other, "ours").expect("a file");
        fs::rename(&other, &file).expect("in its place");
        assert!(!shown.is_there());
        assert!(!shown.put(b"ours, and new").expect("refused"));
        drop(shown);
        assert_eq!(names(&file), [LOCK, "debug-sandbox-service.json"]);
        drop(Shown::new(runtime.path()).expect("a place"));
        assert_eq!(fs::read_to_string(&file).expect("the file"), "ours");
    }

    #[test]
    fn what_a_killed_one_left_is_deleted() {
        // At each point of the way from one file to the next: which names are there,
        // and which of them are the same file.
        for left in [
            &[(OWN[0], "1")][..],
            &[(OWN[0], "1"), ("", "1")],
            &[(OWN[0], "1"), ("", "1"), (OWN[1], "2")],
            &[(OWN[0], "1"), ("", "1"), (OWN[1], "2"), (PLACING, "2")],
            &[(OWN[0], "1"), ("", "2"), (OWN[1], "2")],
            &[("", "2"), (OWN[1], "2")],
        ] {
            let (runtime, file) = place();
            drop(Shown::new(runtime.path()).expect("a place"));
            let folder = file.parent().expect("a folder");
            for (name, content) in left {
                let source = runtime.path().join(content);
                if !source.exists() {
                    fs::write(&source, content).expect("a file");
                }
                let name = if name.is_empty() {
                    file.clone()
                } else {
                    folder.join(name)
                };
                fs::hard_link(source, name).expect("a link");
            }
            let shown = Shown::new(runtime.path()).expect("a place");
            assert_eq!(names(&file), [LOCK], "{left:?}");
            drop(shown);
        }
    }
}
