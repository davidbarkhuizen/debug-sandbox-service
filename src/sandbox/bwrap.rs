//! The arguments of `bwrap`.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

use super::{Error, Order};

/// The size of each folder in memory that the program can write to.
const WRITABLE: &str = "64000000";

/// What makes the sandbox, with a zero byte after each argument, for `--args`.
/// On the command line, a program could read it in `/proc/1/cmdline`, with the
/// paths of this machine.
pub fn arguments(order: &Order) -> Result<Vec<u8>, Error> {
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
    list.add([OsStr::new("--ro-bind"), order.work.as_os_str()])?;
    list.add(["/work"])?;
    list.add(["--size", WRITABLE, "--tmpfs", "/tmp"])?;

    list.add(["--proc", "/proc"])?;
    // The names of the keys that the account has in the kernel.
    list.add(["--ro-bind", "/dev/null", "/proc/keys"])?;
    // `--dev` makes a folder in memory without a size, so nothing may write
    // there, but in `/dev/shm`.
    list.add(["--dev", "/dev", "--remount-ro", "/dev"])?;
    list.add(["--size", WRITABLE, "--tmpfs", "/dev/shm"])?;

    list.add(["--remount-ro", "/", "--chdir", "/tmp"])?;
    Ok(list.0)
}

/// The program and its arguments. They do not go by `--args`, which takes
/// only options.
pub fn command(order: &Order) -> Result<Vec<OsString>, Error> {
    let mut command = vec![OsString::from("--"), order.program.clone()];
    command.extend(order.arguments.iter().cloned());
    for text in &command {
        check(text)?;
    }
    Ok(command)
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
            check(argument)?;
            self.0.extend_from_slice(argument.as_bytes());
            self.0.push(0);
        }
        Ok(())
    }
}

/// A zero byte would begin a new argument, and so could open the sandbox.
fn check(text: &OsStr) -> Result<(), Error> {
    if text.as_bytes().contains(&0) {
        return Err(Error::Invalid);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;

    use super::*;

    fn order(work: &[u8]) -> Order {
        Order {
            work: PathBuf::from(OsString::from_vec(work.to_vec())),
            program: "/work/seven".into(),
            arguments: vec!["--bind".into(), "/".into()],
        }
    }

    #[test]
    fn a_zero_byte_cannot_add_an_argument() {
        assert!(arguments(&order(b"/var/tmp/a")).is_ok());
        let hostile = order(b"/var/tmp/a\0/work\0--bind\0/\0/host");
        assert!(matches!(arguments(&hostile), Err(Error::Invalid)));

        let mut hostile = order(b"/var/tmp/a");
        hostile.arguments.push(OsString::from_vec(b"a\0b".to_vec()));
        assert!(matches!(command(&hostile), Err(Error::Invalid)));
    }

    #[test]
    fn the_folder_is_an_absolute_path() {
        for path in [&b""[..], b"work", b"--bind"] {
            assert!(matches!(arguments(&order(path)), Err(Error::Invalid)));
        }
    }

    #[test]
    fn what_the_program_gets_is_no_option_of_bwrap() {
        let command = command(&order(b"/var/tmp/a")).expect("a command");
        assert_eq!(command, ["--", "/work/seven", "--bind", "/"]);
    }
}
