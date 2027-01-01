//! Which files of `/work` a program left new or changed. The starter looks, as
//! the service never opens anything that was made in a sandbox.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// The most files that are named.
pub const LISTED: usize = 20;

/// The most entries of folders that are looked at, and the deepest folder. So a
/// program cannot hold this up, or fill the memory.
const LOOKED_AT: usize = 10_000;
const DEPTH: usize = 20;

/// The most characters of a path that are kept.
const LONGEST: usize = 300;

/// The folder that is looked at.
pub const WORK: &str = "/work";

/// A file by its path in `/work`. The program made the name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Left {
    pub path: String,
    pub size: u64,
}

/// When each file was changed last, by its path. No program can set that time.
pub type Times = BTreeMap<OsString, (i64, i64)>;

/// To be asked before the program starts.
pub fn before(work: &Path) -> io::Result<Times> {
    let mut times = Times::new();
    look(work, |path, _, time| {
        times.insert(path, time);
    })?;
    Ok(times)
}

/// To be asked when nothing runs any more. It is for [`read`].
pub fn after(work: &Path, before: &Times) -> Vec<u8> {
    let (mut first, mut count) = (BTreeSet::new(), 0u64);
    // What cannot be looked at is left out.
    let _ = look(work, |path, size, time| {
        if before.get(&path) != Some(&time) {
            count += 1;
            first.insert((path, size));
            if first.len() > LISTED {
                first.pop_last();
            }
        }
    });
    let mut list = format!("{count}\0").into_bytes();
    for (path, size) in first {
        list.extend(format!("{size}\0").bytes());
        list.extend(path.as_bytes());
        list.push(0);
    }
    list
}

/// Goes through all files, and not through links.
fn look(work: &Path, mut found: impl FnMut(OsString, u64, (i64, i64))) -> io::Result<()> {
    let mut folders = vec![(work.to_owned(), 0)];
    let mut looked_at = 0;
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = folder.read_dir() else {
            continue;
        };
        for entry in entries.flatten() {
            looked_at += 1;
            if looked_at > LOOKED_AT {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            let path: PathBuf = entry.path();
            // Of a link, this is about the link.
            let Ok(about) = entry.metadata() else {
                continue;
            };
            if about.is_dir() && depth < DEPTH {
                folders.push((path, depth + 1));
            } else if about.is_file()
                && let Ok(path) = path.strip_prefix(work)
            {
                let time = (about.ctime(), about.ctime_nsec());
                found(path.as_os_str().to_owned(), about.len(), time);
            }
        }
    }
    Ok(())
}

/// What the starter wrote. It is not trusted: what does not fit is left out.
pub fn read(list: &[u8]) -> (Vec<Left>, u64) {
    let mut texts = list.split(|byte| *byte == 0).map(String::from_utf8_lossy);
    let number = |texts: &mut dyn Iterator<Item = std::borrow::Cow<str>>| {
        texts.next().and_then(|text| text.parse::<u64>().ok())
    };
    let Some(count) = number(&mut texts) else {
        return (Vec::new(), 0);
    };
    let mut all = Vec::new();
    while all.len() < LISTED
        && let Some(size) = number(&mut texts)
        && let Some(path) = texts.next()
    {
        let path = path.chars().take(LONGEST).collect();
        all.push(Left { path, size });
    }
    let count = count.max(all.len() as u64);
    (all, count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_read_as_far_as_it_fits() {
        let left = |path: &str, size| Left {
            path: path.into(),
            size,
        };
        let good = b"2\x007\0a/b\x000\0\xff\n\0";
        let all = vec![left("a/b", 7), left("\u{fffd}\n", 0)];
        assert_eq!(read(good), (all, 2));
        assert_eq!(read(b"0\0"), (vec![], 0));
        for bad in [
            &b""[..],
            b"\0",
            b"-1\0",
            b"x\x001\0a\0",
            b"99999999999999999999\0",
        ] {
            assert_eq!(read(bad), (vec![], 0), "{bad:?}");
        }
        assert_eq!(read(b"5\x001\0a\0x\0b\0"), (vec![left("a", 1)], 5));
        // More than it says, and more than there may be.
        let many = [&b"1\0"[..], &b"1\0a\0".repeat(50)].concat();
        let (all, count) = read(&many);
        assert_eq!((all.len(), count), (LISTED, LISTED as u64));
        let long = [b"1\x001\0", &[b'a'; 5_000][..], b"\0"].concat();
        assert_eq!(read(&long).0[0].path.len(), LONGEST);
    }

    #[test]
    fn what_is_new_or_changed_is_found() {
        let folder = tempfile::tempdir().expect("a folder");
        let (root, write) = (folder.path(), std::fs::write::<PathBuf, &str>);
        std::fs::create_dir_all(root.join("a/b")).expect("folders");
        write(root.join("a/b/c"), "1").expect("a file");
        std::os::unix::fs::symlink("/", root.join("link")).expect("a link");
        let mut all = Vec::new();
        look(root, |path, size, _| all.push((path, size))).expect("looked at");
        assert_eq!(all, [("a/b/c".into(), 1)]);

        let before = before(root).expect("looked at");
        assert_eq!(after(root, &before), b"0\0");
        for number in 10..50 {
            write(root.join(number.to_string()), "").expect("a file");
        }
        // No more than the service takes.
        let list = after(root, &before);
        assert_eq!(
            list.iter().filter(|byte| **byte == 0).count(),
            1 + 2 * LISTED
        );
        let (all, count) = read(&list);
        assert_eq!((&*all[0].path, &*all[19].path, count), ("10", "29", 40));
    }
}
