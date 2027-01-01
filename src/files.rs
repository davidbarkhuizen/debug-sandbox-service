//! The service's own folder. No sandbox can write to it.
//!
//! It lies in a folder such as `/var/tmp`, where anybody can write. So its name
//! cannot be guessed, it is for this account alone, and nothing is opened
//! through a link. An earlier service that was killed can have left one.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};

use rustix::fs::{
    AtFlags, Dir, FileType, FlockOperation, Mode, OFlags, ResolveFlags, fchmod, flock, fstat,
    mkdirat, open, openat2, renameat, unlinkat,
};
use rustix::io::Errno;
use rustix::rand::{GetRandomFlags, getrandom};

use crate::sandbox::LARGEST;

/// How the names of the folders of all services begin. 32 hexadecimal digits
/// follow.
const PREFIX: &str = "debug-sandbox-service-";

/// This file says that a service made the folder.
const MARK: &str = "made-by-debug-sandbox-service";

/// Hidden, so that no name of a client can be the same.
const UNFINISHED: &str = ".unfinished";

/// All files of one folder together: 64 MB.
pub const ROOM: u64 = 64_000_000;

/// The most files of one folder.
pub const FILES: usize = 500;

/// The most parts of a path, so that deleting has an end.
const DEPTH: usize = 10;

/// The names that a client can give to files: 1 to 100 letters, digits, `.`, `_`
/// and `-`, beginning with a letter, a digit or `_`. So none is a path, or an
/// option of a program.
pub fn is_name(name: &str) -> bool {
    let first = name.as_bytes().first();
    first.is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
        && name.len() <= 100
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// The paths that a client can give to files of a folder: up to 10 names by
/// [`is_name`], with `/` between them. So none leads out of it.
pub fn is_path(path: &str) -> bool {
    path.split('/').all(is_name) && path.split('/').count() <= DEPTH
}

/// The folder of this service. It is deleted when this is dropped, with all
/// that the service made in it.
#[derive(Debug)]
pub struct Home {
    parent: OwnedFd,
    name: String,
    path: PathBuf,
    /// Locked as long as the service runs, also if it is killed. Then others
    /// know that it is in use: a service that starts, and systemd-tmpfiles,
    /// which deletes what is old in `/var/tmp`.
    folder: OwnedFd,
}

impl Home {
    /// Makes a folder in `parent`, and deletes what earlier services left there.
    /// `parent` may be changed only by this account and by root, or has to be
    /// one where each can delete only what is their own, as `/var/tmp`.
    pub fn new(parent: &Path) -> io::Result<Home> {
        let path = parent;
        let parent = open(path, FOLDER, Mode::empty())?;
        let about = fstat(&parent)?;
        let (sticky, others) = (0o1000, 0o022);
        let owner = [0, rustix::process::geteuid().as_raw()].contains(&about.st_uid);
        if !owner || (about.st_mode & others != 0 && about.st_mode & sticky == 0) {
            return Err(io::Error::other("others can change this folder"));
        }
        // It is no reason not to start if something old stays there.
        let _ = clean(&parent);

        let name = format!("{PREFIX}{}", random::<16>()?);
        // This fails if the name is taken, also by a link.
        mkdirat(&parent, &name, Mode::RWXU)?;
        let folder = open_own(&parent, &name)?;
        // Before the mark, so that no other service takes it for an old one. One
        // that looks for old folders just now can have the lock for a moment.
        flock(&folder, FlockOperation::LockExclusive)?;
        create(&folder, MARK, Mode::RUSR)?;
        Ok(Home {
            path: path.join(&name),
            parent,
            name,
            folder,
        })
    }

    /// A new empty folder, for what is built or for sources.
    pub fn folder(&self) -> io::Result<Folder> {
        let name = random::<16>()?;
        mkdirat(&self.folder, &name, Mode::RWXU)?;
        Ok(Folder {
            folder: open_own(&self.folder, &name)?,
            home: self.folder.try_clone()?,
            path: self.path.join(&name),
            name,
            sizes: BTreeMap::new(),
        })
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        // What stays is deleted by the next service.
        let _ = delete_home(&self.parent, &self.name, &self.folder);
    }
}

/// Why a file was not written.
#[derive(Debug)]
pub enum Error {
    /// See [`is_path`].
    Name,
    /// More than [`LARGEST`].
    TooLarge,
    /// There is no room for it in the folder: [`ROOM`] and [`FILES`].
    Full,
    /// This path would be both a file and a folder.
    Conflict(String),
    Failed(io::Error),
}

impl From<Errno> for Error {
    fn from(error: Errno) -> Error {
        Error::Failed(error.into())
    }
}

/// A folder with files that have paths by [`is_path`]. It is deleted when this
/// is dropped.
#[derive(Debug)]
pub struct Folder {
    home: OwnedFd,
    name: String,
    path: PathBuf,
    folder: OwnedFd,
    sizes: BTreeMap<String, u64>,
}

impl Folder {
    /// For [`crate::sandbox::Order`].
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The paths of the files, in order.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.sizes.keys().map(String::as_str)
    }

    /// Writes one file.
    pub fn write(&mut self, path: &str, content: &[u8]) -> Result<(), Error> {
        self.put(&[(path, content)], false)
    }

    /// Writes files, after deleting all others if this is to `start_empty`. If
    /// one of them is not possible, none is written and none deleted.
    pub fn put(&mut self, files: &[(&str, &[u8])], start_empty: bool) -> Result<(), Error> {
        let mut sizes = match start_empty {
            true => BTreeMap::new(),
            false => self.sizes.clone(),
        };
        for (path, content) in files {
            if !is_path(path) {
                return Err(Error::Name);
            }
            if content.len() > LARGEST as usize {
                return Err(Error::TooLarge);
            }
            sizes.insert((*path).to_owned(), content.len() as u64);
        }
        if sizes.len() > FILES || sizes.values().sum::<u64>() > ROOM {
            return Err(Error::Full);
        }
        for path in sizes.keys() {
            let mut above = path.match_indices('/').map(|(end, _)| &path[..end]);
            if let Some(both) = above.find(|folder| sizes.contains_key(*folder)) {
                return Err(Error::Conflict(both.to_owned()));
            }
        }

        if start_empty {
            delete_all(&self.folder, DEPTH).map_err(Error::Failed)?;
            self.sizes.clear();
        }
        for (path, content) in files {
            self.write_one(path, content)?;
            self.sizes.insert((*path).to_owned(), content.len() as u64);
        }
        Ok(())
    }

    /// The file takes the place of an old one in one step, so nobody sees a half
    /// of it, and a program that has the old one open keeps it.
    fn write_one(&self, path: &str, content: &[u8]) -> Result<(), Error> {
        // Left only if writing failed before.
        match unlinkat(&self.folder, UNFINISHED, AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => {}
            Err(error) => return Err(error.into()),
        }
        // Each file can be run, so that it is the kernel that says whether it is
        // a program. And a program can change its own, in the layer over them.
        let mut file = File::from(create(&self.folder, UNFINISHED, Mode::RWXU)?);
        file.write_all(content).map_err(Error::Failed)?;
        drop(file);

        let mut folder = self.folder.try_clone().map_err(Error::Failed)?;
        let mut rest = path;
        while let Some((name, more)) = rest.split_once('/') {
            match mkdirat(&folder, name, Mode::RWXU) {
                Ok(()) | Err(Errno::EXIST) => {}
                Err(error) => return Err(error.into()),
            }
            folder = open_own(&folder, name).map_err(Error::Failed)?;
            rest = more;
        }
        renameat(&self.folder, UNFINISHED, &folder, rest)?;
        Ok(())
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        // What stays is deleted with the folder of the service.
        let _ = delete_folder(&self.home, &self.name);
    }
}

pub(crate) const FOLDER: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

/// Not through a link, not out of the folder, and not into something mounted.
pub(crate) const INSIDE: ResolveFlags = ResolveFlags::BENEATH
    .union(ResolveFlags::NO_SYMLINKS)
    .union(ResolveFlags::NO_XDEV);

/// Opens a folder that has to belong to this account, and to nobody else.
pub(crate) fn open_own(parent: &OwnedFd, name: &str) -> io::Result<OwnedFd> {
    let folder = openat2(parent, name, FOLDER, Mode::empty(), INSIDE)?;
    let about = fstat(&folder)?;
    if about.st_uid != rustix::process::geteuid().as_raw() || about.st_mode & 0o7777 != 0o700 {
        return Err(io::Error::other("this folder is not the service's own"));
    }
    Ok(folder)
}

/// A new file, open for writing. `mode` holds whatever the umask is.
pub(crate) fn create(folder: &OwnedFd, name: &str, mode: Mode) -> Result<OwnedFd, Errno> {
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC;
    let file = openat2(folder, name, flags, mode, INSIDE)?;
    fchmod(&file, mode)?;
    Ok(file)
}

/// Bytes that cannot be guessed, as hexadecimal digits.
pub(crate) fn random<const BYTES: usize>() -> io::Result<String> {
    let mut bytes = [0u8; BYTES];
    // Up to 256 come whole or not at all.
    getrandom(&mut bytes, GetRandomFlags::empty())?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn is_random(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| b"0123456789abcdef".contains(&byte))
}

/// Deletes the folders that earlier services left. Each has to have such a name,
/// belong to this account alone, have the mark, and not be locked.
fn clean(parent: &OwnedFd) -> io::Result<()> {
    for name in names(parent)? {
        if !name.strip_prefix(PREFIX).is_some_and(is_random) {
            continue;
        }
        let Ok(folder) = open_own(parent, &name) else {
            continue;
        };
        if flock(&folder, FlockOperation::NonBlockingLockExclusive).is_ok() && has_mark(&folder) {
            // One that cannot be deleted does not keep the others.
            let _ = delete_home(parent, &name, &folder);
        }
    }
    Ok(())
}

fn has_mark(folder: &OwnedFd) -> bool {
    let flags = OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    openat2(folder, MARK, flags, Mode::empty(), INSIDE)
        .and_then(fstat)
        .is_ok_and(|about| FileType::from_raw_mode(about.st_mode).is_file())
}

/// Deletes the folder of a service, if there is nothing else in it than what
/// services make. The mark goes last, so that a part can be deleted later.
fn delete_home(parent: &OwnedFd, name: &str, folder: &OwnedFd) -> io::Result<()> {
    let mut all = true;
    for name in names(folder)? {
        if is_random(&name) {
            all &= delete_folder(folder, &name).is_ok();
        } else {
            all &= name == MARK;
        }
    }
    if !all {
        return Err(Errno::NOTEMPTY.into());
    }
    unlinkat(folder, MARK, AtFlags::empty())?;
    unlinkat(parent, name, AtFlags::REMOVEDIR)?;
    Ok(())
}

/// Deletes a folder that [`Home::folder`] made.
fn delete_folder(home: &OwnedFd, name: &str) -> io::Result<()> {
    delete_all(&open_own(home, name)?, DEPTH)?;
    unlinkat(home, name, AtFlags::REMOVEDIR)?;
    Ok(())
}

/// Deletes what is in a folder, and folders in it up to so many parts of a path.
/// A link is deleted, and not what it leads to. A folder that the service cannot
/// have made stays: one with another name, or that is not for this account alone.
fn delete_all(folder: &OwnedFd, parts: usize) -> io::Result<()> {
    for name in names(folder)? {
        match unlinkat(folder, &name, AtFlags::empty()) {
            Err(Errno::ISDIR) if parts > 1 && is_name(&name) => {
                delete_all(&open_own(folder, &name)?, parts - 1)?;
                unlinkat(folder, &name, AtFlags::REMOVEDIR)?;
            }
            deleted => deleted?,
        }
    }
    Ok(())
}

/// What is in a folder. Names that are not UTF-8 are none of the service's.
fn names(folder: &OwnedFd) -> io::Result<Vec<String>> {
    let mut names = Vec::new();
    for entry in Dir::read_from(folder)? {
        if let Ok(name) = entry?.file_name().to_str()
            && name != "."
            && name != ".."
        {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}
