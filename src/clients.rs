//! The file by which clients find the service. It has the address and the secret.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use rustix::fs::{
    AtFlags, Gid, Mode, OFlags, fchmod, fchown, fstat, mkdirat, open, openat2, renameat, unlinkat,
};
use rustix::io::Errno;
use serde_json::json;

use crate::files::{FOLDER, INSIDE, create, open_own};
use crate::http::Secret;
use crate::tools::table::{INTERFACE, NAME};

/// The group that may read the file of the unit of the system.
const GROUP: &str = "sandbox-client";

/// Clients pass over it, as it does not end in `.json`.
const UNFINISHED: &str = ".debug-sandbox-service.unfinished";

/// Where the file goes.
#[derive(Debug)]
pub struct Place {
    folder: OwnedFd,
    name: String,
    /// Who may read it, beside this account.
    group: Option<Gid>,
}

impl Place {
    /// By the environment: systemd sets `RUNTIME_DIRECTORY` for the unit of the
    /// system, and `XDG_RUNTIME_DIR` is there for the programs of a user.
    pub fn find() -> io::Result<Place> {
        let system = std::env::var_os("RUNTIME_DIRECTORY").filter(|path| !path.is_empty());
        if let Some(folder) = system {
            return Place::of_system(Path::new(&folder), GROUP);
        }
        Place::of_user(&runtime_of_user()?)
    }

    /// The place of the common interface: only this user can read it.
    pub fn of_user(runtime: &Path) -> io::Result<Place> {
        Ok(Place {
            folder: folder_of_user(runtime)?,
            name: format!("{NAME}.json"),
            group: None,
        })
    }

    /// For a machine of its own, where clients come with another account.
    pub fn of_system(path: &Path, group: &str) -> io::Result<Place> {
        let folder = open(path, FOLDER, Mode::empty()).map_err(|error| at(path, error))?;
        let about = fstat(&folder)?;
        if about.st_uid != rustix::process::geteuid().as_raw() || about.st_mode & 0o022 != 0 {
            return Err(at(path, "others can change this folder"));
        }
        let groups = fs::read_to_string("/etc/group")?;
        let id = id_of(&groups, group)
            .ok_or_else(|| io::Error::other(format!("there is no group {group}")))?;
        Ok(Place {
            folder,
            name: "service.json".into(),
            group: Some(Gid::from_raw(id)),
        })
    }

    /// Writes the file, whole or not at all.
    pub fn announce(self, port: u16, secret: &Secret) -> io::Result<Announced> {
        let content = json!({
            "interface": INTERFACE,
            "name": NAME,
            "address": format!("http://127.0.0.1:{port}"),
            "secret": secret.reveal(),
        });
        let content = content.to_string().into_bytes();
        // Left only if a service was killed just then.
        match unlinkat(&self.folder, UNFINISHED, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => {}
            Err(error) => return Err(error.into()),
        }
        let mode = Mode::RUSR | Mode::WUSR;
        let mut file = File::from(create(&self.folder, UNFINISHED, mode)?);
        if let Some(group) = self.group {
            fchown(&file, None, Some(group))
                .map_err(|error| io::Error::other(format!("not in the group {GROUP}: {error}")))?;
            // Only now, as before it would have been for another group.
            fchmod(&file, mode | Mode::RGRP)?;
        }
        file.write_all(&content)?;
        renameat(&self.folder, UNFINISHED, &self.folder, &self.name)?;
        Ok(Announced {
            folder: self.folder,
            name: self.name,
            content,
        })
    }
}

/// By `XDG_RUNTIME_DIR`, which is there for the programs of a user.
pub(crate) fn runtime_of_user() -> io::Result<PathBuf> {
    let path = std::env::var_os("XDG_RUNTIME_DIR").filter(|path| !path.is_empty());
    path.map(PathBuf::from).ok_or_else(|| {
        io::Error::other("XDG_RUNTIME_DIR is not set, so no client could find the service")
    })
}

/// The folder of the common interface. It is made if it is missing.
pub(crate) fn folder_of_user(runtime: &Path) -> io::Result<OwnedFd> {
    let parent = open(runtime, FOLDER, Mode::empty()).map_err(|error| at(runtime, error))?;
    let path = runtime.join("tool-servers");
    match mkdirat(&parent, "tool-servers", Mode::RWXU) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(error) => return Err(at(&path, error)),
    }
    open_own(&parent, "tool-servers")
        .map_err(|_| at(&path, "this has to be a folder of yours, with mode 700"))
}

/// The file is deleted when this is dropped.
pub struct Announced {
    folder: OwnedFd,
    name: String,
    content: Vec<u8>,
}

impl Drop for Announced {
    fn drop(&mut self) {
        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let file = openat2(&self.folder, &self.name, flags, Mode::empty(), INSIDE);
        let mut content = Vec::new();
        let read = file.map(|file| File::from(file).take(10_000).read_to_end(&mut content));
        // Another service may have written its own meanwhile.
        if matches!(read, Ok(Ok(_))) && content == self.content {
            let _ = unlinkat(&self.folder, &self.name, AtFlags::empty());
        }
    }
}

fn at(path: &Path, error: impl std::fmt::Display) -> io::Error {
    io::Error::other(format!("{}: {error}", path.display()))
}

/// The number of a group, by the text of `/etc/group`.
fn id_of(groups: &str, name: &str) -> Option<u32> {
    groups.lines().find_map(|line| {
        let mut fields = line.split(':');
        (fields.next()? == name).then(|| fields.nth(1)?.parse().ok())?
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_are_found_by_their_whole_name() {
        let groups = "root:x:0:\nsandbox-client-2:x:7:\nsandbox-client:x:993:a,b\nodd\n";
        assert_eq!(id_of(groups, "sandbox-client"), Some(993));
        assert_eq!(id_of(groups, "sandbox"), None);
        assert_eq!(id_of(groups, "odd"), None);
    }
}
