//! The arguments of `bwrap`.

use std::ffi::OsStr;
use std::os::fd::RawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use super::{Error, Kind, Order};

/// Files of `/proc` that say something about the machine, its kernel or the keys
/// of the account: what it was started with, its disks and its modules. From
/// `interrupts`, a program could see when somebody types.
const CLOSED: [&str; 11] = [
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
];

/// The path of the starter inside.
pub const STARTER: &str = "/starter";

/// The size of each folder in memory that the program can write to.
const WRITABLE: &str = "64000000";

/// What makes the sandbox, with a zero byte after each argument, for `--args`.
/// On the command line, a program could read it in `/proc/1/cmdline`, with the
/// paths of this machine.
/// `starter` and `filter` are the numbers of open files with that program, and
/// with [`super::filter::program`].
pub fn arguments(order: &Order, starter: RawFd, filter: RawFd) -> Result<Vec<u8>, Error> {
    if !order.work.is_absolute() {
        return Err(Error::Invalid);
    }
    let mut list = List::default();
    list.add(["--unshare-all", "--unshare-user", "--unshare-cgroup"])?;
    list.add(["--disable-userns", "--die-with-parent", "--new-session"])?;
    list.add(["--clearenv", "--setenv", "PATH", "/usr/bin"])?;
    // Otherwise the program reads the name of this machine.
    list.add(["--hostname", "sandbox"])?;

    list.add(["--ro-bind", "/usr", "/usr"])?;
    list.add(["--symlink", "usr/lib", "/lib"])?;
    list.add(["--symlink", "usr/lib64", "/lib64"])?;
    list.add(["--symlink", "usr/bin", "/bin"])?;
    // `cc` is a link to it.
    list.add(["--ro-bind", "/etc/alternatives", "/etc/alternatives"])?;
    if order.kind.is_tree() {
        // What is written goes into memory, which counts for the program, and is
        // gone with the sandbox. The folder itself is never written to.
        list.add([OsStr::new("--overlay-src"), order.work.as_os_str()])?;
        list.add(["--tmp-overlay", "/work"])?;
    } else {
        list.add([OsStr::new("--ro-bind"), order.work.as_os_str()])?;
        list.add(["/work"])?;
    }
    list.add(["--size", WRITABLE, "--tmpfs", "/tmp"])?;
    if let Kind::Build(build) = &order.kind {
        if !build.source.is_absolute() {
            return Err(Error::Invalid);
        }
        list.add([OsStr::new("--ro-bind"), build.source.as_os_str()])?;
        list.add(["/src"])?;
        // In memory and with a size: a limit for one file does not limit how
        // many there are.
        list.add(["--size", WRITABLE, "--tmpfs", "/out"])?;
    }

    list.add(["--proc", "/proc"])?;
    for name in CLOSED {
        let path = format!("/proc/{name}");
        // Not each kernel has all of them.
        if Path::new(&path).exists() {
            list.add(["--ro-bind", "/dev/null", &path])?;
        }
    }
    // `--dev` makes a folder in memory without a size, so nothing may write
    // there, but in `/dev/shm`.
    list.add(["--dev", "/dev", "--remount-ro", "/dev"])?;
    list.add(["--size", WRITABLE, "--tmpfs", "/dev/shm"])?;

    // A copy, as `mountinfo` would show the path of a file that is bound. It can
    // be run and not read: it has paths of the machine where it was built. The
    // kernel also keeps such a process closed to others from its beginning.
    list.add(["--perms", "0111", "--file", &starter.to_string(), STARTER])?;

    let start = match order.kind {
        Kind::Tree | Kind::Telling => "/work",
        Kind::Program | Kind::Build(_) => "/tmp",
    };
    list.add(["--remount-ro", "/", "--chdir", start])?;
    list.add(["--seccomp", &filter.to_string()])?;
    Ok(list.0)
}

#[derive(Default)]
struct List(Vec<u8>);

impl List {
    fn add<T: AsRef<OsStr>>(
        &mut self,
        arguments: impl IntoIterator<Item = T>,
    ) -> Result<(), Error> {
        for argument in arguments {
            let argument = argument.as_ref();
            // A zero byte would begin a new argument, and so could open the
            // sandbox.
            if argument.as_bytes().contains(&0) {
                return Err(Error::Invalid);
            }
            self.0.extend_from_slice(argument.as_bytes());
            self.0.push(0);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;

    use super::*;
    use crate::sandbox::groups::Limits;

    fn with_folder(work: &[u8]) -> Result<Vec<u8>, Error> {
        let order = Order {
            work: PathBuf::from(OsString::from_vec(work.to_vec())),
            program: "/work/seven".into(),
            arguments: Vec::new(),
            environment: Vec::new(),
            limits: Limits::ONE,
            kind: Kind::Program,
        };
        arguments(&order, 5, 6)
    }

    #[test]
    fn a_zero_byte_cannot_add_an_argument() {
        assert!(with_folder(b"/var/tmp/a").is_ok());
        let hostile = b"/var/tmp/a\0/work\0--bind\0/\0/host";
        assert!(matches!(with_folder(hostile), Err(Error::Invalid)));
    }

    #[test]
    fn the_folder_is_an_absolute_path() {
        for path in [&b""[..], b"work", b"--bind"] {
            assert!(matches!(with_folder(path), Err(Error::Invalid)));
        }
    }
}
