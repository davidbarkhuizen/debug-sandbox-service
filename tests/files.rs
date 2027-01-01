//! The folder of the service in a folder where anybody can write, and what
//! earlier services left there.

mod common;

use std::fs::{self, File, Permissions};
use std::io::Read;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use common::folder;
use debug_sandbox_service::files::{Error, Home, is_name, is_path};
use rustix::fs::{FlockOperation, flock};

const MARK: &str = "made-by-debug-sandbox-service";

/// As `/var/tmp` is, but for one test alone.
fn public() -> tempfile::TempDir {
    let folder = folder();
    fs::set_permissions(folder.path(), Permissions::from_mode(0o1777)).expect("a mode");
    folder
}

/// What a service that was killed leaves. `digit` makes the name.
fn left_behind(parent: &Path, digit: char) -> PathBuf {
    let digits: String = std::iter::repeat_n(digit, 32).collect();
    let path = parent.join(format!("debug-sandbox-service-{digits}"));
    make_folder(&path);
    fs::write(path.join(MARK), "").expect("a mark");
    let inner = path.join(digits);
    make_folder(&inner);
    fs::write(inner.join("seven"), "content").expect("a file");
    path
}

fn make_folder(path: &Path) {
    let made = fs::DirBuilder::new().mode(0o700).create(path);
    made.expect("a folder");
}

fn folders(parent: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(parent).expect("a folder");
    entries
        .map(|entry| entry.expect("an entry").path())
        .collect()
}

#[test]
fn a_folder_is_for_this_account_alone_and_goes_at_the_end() {
    let parent = public();
    let home = Home::new(parent.path()).expect("a folder");
    let mut first = home.folder().expect("a folder");
    let second = home.folder().expect("a folder");
    first.write("seven", b"content").expect("a file");

    let [path] = &folders(parent.path())[..] else {
        panic!("one folder")
    };
    for path in [path.as_path(), first.path(), second.path()] {
        assert_eq!(fs::metadata(path).expect("it").mode() & 0o7777, 0o700);
    }
    assert_ne!(first.path(), second.path());
    // This also keeps systemd-tmpfiles from deleting it as old.
    let lock = File::open(path).expect("the folder");
    assert!(flock(&lock, FlockOperation::NonBlockingLockExclusive).is_err());

    let gone = first.path().to_owned();
    drop(first);
    assert!(!gone.exists() && second.path().exists());
    drop((second, home));
    assert_eq!(folders(parent.path()), [] as [PathBuf; 0]);
}

#[test]
fn what_an_earlier_service_left_is_deleted_and_nothing_else() {
    let parent = public();
    let victim = folder();
    fs::write(victim.path().join(MARK), "").expect("a mark");
    fs::write(victim.path().join("precious"), "content").expect("a file");
    fs::set_permissions(victim.path(), Permissions::from_mode(0o700)).expect("a mode");

    let old = left_behind(parent.path(), 'a');
    // Links in it are deleted, and not what they lead to.
    let inner = old.join("a".repeat(32));
    symlink(victim.path(), inner.join("link")).expect("a link");
    symlink(victim.path().join("precious"), inner.join("file")).expect("a link");
    // The same in folders of a program, as deep as they can be.
    let mut deep = inner;
    for _ in 0..9 {
        deep.push("deep");
        make_folder(&deep);
        fs::write(deep.join("seven"), "content").expect("a file");
        symlink(victim.path(), deep.join("link")).expect("a link");
    }

    let mut others = Vec::new();
    // A link to a folder that looks like one of a service.
    let link = parent
        .path()
        .join(format!("debug-sandbox-service-{}", "b".repeat(32)));
    symlink(victim.path(), &link).expect("a link");
    others.push(link);
    // Without the mark.
    let other = left_behind(parent.path(), 'c');
    fs::remove_file(other.join(MARK)).expect("the mark");
    others.push(other);
    // The mark is a link.
    let other = left_behind(parent.path(), 'd');
    fs::remove_file(other.join(MARK)).expect("the mark");
    symlink(victim.path().join(MARK), other.join(MARK)).expect("a link");
    others.push(other);
    // Open to others.
    let other = left_behind(parent.path(), 'e');
    fs::set_permissions(&other, Permissions::from_mode(0o755)).expect("a mode");
    others.push(other);
    // Another name.
    let other = parent.path().join("debug-sandbox-service-mine");
    fs::rename(left_behind(parent.path(), 'f'), &other).expect("a name");
    others.push(other);

    let _home = Home::new(parent.path()).expect("a folder");
    assert!(!old.exists());
    for other in others {
        assert!(fs::symlink_metadata(&other).is_ok(), "{other:?}");
        let files = [
            other.join("precious"),
            other.join("c".repeat(32)).join("seven"),
        ];
        let is_link = fs::symlink_metadata(&other).expect("it").is_symlink();
        assert!(!is_link || files[0].exists());
    }
    assert_eq!(folders(victim.path()).len(), 2);
}

/// Something that no service makes, in a folder that one made.
#[test]
fn what_the_service_did_not_make_stays() {
    let parent = public();
    let first = left_behind(parent.path(), 'a');
    fs::write(first.join("notes"), "precious").expect("a file");
    let second = left_behind(parent.path(), 'b');
    let inner = second.join("b".repeat(32));
    // Such a name has no folder of a client, and such a mode none of the service.
    make_folder(&inner.join(".deeper"));
    fs::write(inner.join(".deeper/notes"), "precious").expect("a file");
    let open = left_behind(parent.path(), 'c');
    let open = open.join("c".repeat(32)).join("open");
    make_folder(&open);
    fs::write(open.join("notes"), "precious").expect("a file");
    fs::set_permissions(&open, Permissions::from_mode(0o755)).expect("a mode");

    for _ in 0..2 {
        let _home = Home::new(parent.path()).expect("a folder");
        let paths = [
            first.join("notes"),
            inner.join(".deeper/notes"),
            open.join("notes"),
        ];
        for path in paths {
            assert_eq!(fs::read(path).expect("it is there"), b"precious");
        }
        // So that a later service can go on, once it is gone.
        assert!(first.join(MARK).exists() && second.join(MARK).exists());
    }
}

/// Needs a folder of another account, so the rights of CI.
#[test]
fn a_folder_of_somebody_else_stays() {
    if std::env::var_os("CI").is_none() {
        println!("SKIPPED: this needs an administrator, as in CI");
        return;
    }
    let sudo = |arguments: &[&str]| {
        let status = Command::new("/usr/bin/sudo")
            .arg("-n")
            .args(arguments)
            .status();
        assert!(status.expect("sudo starts").success(), "{arguments:?}");
    };
    let parent = public();
    let other = left_behind(parent.path(), 'a');
    let path = other.to_str().expect("a path");
    sudo(&["chown", "-R", "nobody", path]);
    let _home = Home::new(parent.path()).expect("a folder");
    sudo(&["test", "-f", &format!("{path}/{}/seven", "a".repeat(32))]);

    // And it is no place for a folder of the service.
    sudo(&["chmod", "0755", path]);
    assert!(Home::new(&other).is_err());
    sudo(&["rm", "-r", path]);
}

#[test]
fn two_services_do_not_disturb_each_other() {
    let parent = public();
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..50 {
                    let home = Home::new(parent.path()).expect("a folder");
                    let mut work = home.folder().expect("a folder");
                    work.write("seven", b"content").expect("a file");
                    let path = work.path().join("seven");
                    assert_eq!(fs::read(path).expect("it is there"), b"content");
                }
            });
        }
    });
    assert_eq!(folders(parent.path()), [] as [PathBuf; 0]);
}

#[test]
fn the_place_cannot_be_changed_by_others() {
    let parent = public();
    let open = parent.path().join("open");
    make_folder(&open);
    fs::set_permissions(&open, Permissions::from_mode(0o777)).expect("a mode");
    assert!(Home::new(&open).is_err());
    fs::set_permissions(&open, Permissions::from_mode(0o755)).expect("a mode");
    let link = parent.path().join("link");
    symlink(&open, &link).expect("a link");
    assert!(Home::new(&link).is_err());
    assert!(Home::new(&parent.path().join("missing")).is_err());
    assert!(Home::new(&open).is_ok());
}

#[test]
fn names_are_plain() {
    for name in [
        "a",
        "7",
        "_start",
        "seven.o",
        "a..b",
        "A-b_c.1",
        &"a".repeat(100),
    ] {
        assert!(is_name(name), "{name}");
    }
    let parent = public();
    let home = Home::new(parent.path()).expect("a folder");
    let mut work = home.folder().expect("a folder");
    for name in [
        "",
        ".",
        "..",
        "../a",
        "/a",
        ".unfinished",
        "-o",
        "a b",
        "a\n",
        "a\0",
        "é",
        "a\u{202e}",
        &"a".repeat(101),
    ] {
        assert!(!is_name(name), "{name:?}");
        assert!(matches!(work.write(name, b""), Err(Error::Name)));
    }
    assert_eq!(folders(work.path()), [] as [PathBuf; 0]);
}

#[test]
fn a_file_takes_the_place_of_an_old_one() {
    let parent = public();
    let home = Home::new(parent.path()).expect("a folder");
    let mut work = home.folder().expect("a folder");
    work.write("seven", b"old").expect("a file");
    let path = work.path().join("seven");
    let mut old = File::open(&path).expect("the file");
    work.write("seven", b"new").expect("a file");
    let mut text = String::new();
    old.read_to_string(&mut text).expect("text");
    assert_eq!(
        (text.as_str(), fs::read(&path).expect("it")),
        ("old", b"new".to_vec())
    );
    assert_eq!(folders(work.path()), [path]);
    assert_eq!(work.names().collect::<Vec<_>>(), ["seven"]);
}

#[test]
fn a_folder_has_a_size() {
    let parent = public();
    let home = Home::new(parent.path()).expect("a folder");
    let mut work = home.folder().expect("a folder");
    let large = vec![0; 16_000_000];
    for name in ["a", "b", "c", "d"] {
        work.write(name, &large).expect("room");
    }
    assert!(matches!(work.write("e", b"1"), Err(Error::Full)));
    // One that takes the place of another needs no further room.
    work.write("d", &large).expect("room");
    work.write("d", b"").expect("room");
    work.write("e", b"1").expect("room");
}

/// All files under a folder, with their paths in it, in order.
fn files(folder: &Path) -> Vec<String> {
    let mut all = Vec::new();
    let mut open = vec![folder.to_owned()];
    while let Some(next) = open.pop() {
        for path in folders(&next) {
            if path.is_dir() {
                assert_eq!(fs::metadata(&path).expect("it").mode() & 0o7777, 0o700);
                open.push(path);
            } else {
                let path = path.strip_prefix(folder).expect("in it");
                all.push(path.to_str().expect("UTF-8").to_owned());
            }
        }
    }
    all.sort();
    all
}

#[test]
fn paths_stay_in_the_folder() {
    let deepest = ["a"; 10].join("/");
    for path in ["a", "shop/cart.py", "a/b/c", &deepest] {
        assert!(is_path(path), "{path}");
    }
    let parent = public();
    let home = Home::new(parent.path()).expect("a folder");
    let mut work = home.folder().expect("a folder");
    for path in [
        "",
        "/",
        "/a",
        "a/",
        "a//b",
        "a/../b",
        "../a",
        "a/..",
        "a/./b",
        "a/.b",
        "a/-b",
        "a\\b/c d",
        "a/b\0",
        &format!("{deepest}/a"),
    ] {
        assert!(!is_path(path), "{path:?}");
        // Also one that is good is not written then.
        let files = [("good", &b""[..]), (path, b"")];
        assert!(matches!(work.put(&files, false), Err(Error::Name)));
    }
    assert_eq!(files(work.path()), [""; 0]);

    work.put(&[("a/b/c", b"1"), (&deepest, b"2"), ("a/d", b"3")], false)
        .expect("files");
    let all = ["a/a/a/a/a/a/a/a/a/a", "a/b/c", "a/d"];
    assert_eq!(files(work.path()), all);
    assert_eq!(work.names().collect::<Vec<_>>(), all);
    assert_eq!(fs::read(work.path().join("a/b/c")).expect("it"), b"1");
    let path = work.path().to_owned();
    drop(work);
    assert!(!path.exists());
}

/// Somebody put a link in the place of a folder: nothing is written through it.
#[test]
fn a_link_is_no_way_out() {
    let (parent, victim) = (public(), folder());
    fs::set_permissions(victim.path(), Permissions::from_mode(0o700)).expect("a mode");
    let home = Home::new(parent.path()).expect("a folder");
    let mut work = home.folder().expect("a folder");
    symlink(victim.path(), work.path().join("shop")).expect("a link");
    assert!(matches!(
        work.write("shop/cart.py", b""),
        Err(Error::Failed(_))
    ));
    work.put(&[("main.py", b"")], true).expect("empty");
    assert!(victim.path().exists());
    assert_eq!(files(work.path()), ["main.py"]);
    assert_eq!(files(victim.path()), [""; 0]);
}

#[test]
fn files_are_put_all_or_none() {
    let parent = public();
    let home = Home::new(parent.path()).expect("a folder");
    let mut work = home.folder().expect("a folder");
    work.put(&[("shop/cart.py", b"1"), ("main.py", b"2")], false)
        .expect("files");
    let large = vec![0; 16_000_001];
    let half = &large[1..];
    let is_conflict =
        |result, path: &str| matches!(result, Err(Error::Conflict(both)) if both == path);
    for start_empty in [false, true] {
        let mut put = |files: &[(&str, &[u8])]| work.put(files, start_empty);
        assert!(matches!(
            put(&[("a", b""), ("b", &large)]),
            Err(Error::TooLarge)
        ));
        let much = [
            ("a", half),
            ("b", half),
            ("c", half),
            ("d", half),
            ("e", b"1"),
        ];
        assert!(matches!(put(&much), Err(Error::Full)));
        assert!(is_conflict(put(&[("a", b""), ("a/b/c", b"")]), "a"));
        assert!(is_conflict(put(&[("a/b/c", b""), ("a/b", b"")]), "a/b"));
    }
    // Also with files that are there.
    assert!(is_conflict(work.write("shop", b""), "shop"));
    assert!(is_conflict(work.write("main.py/a", b""), "main.py"));
    assert_eq!(files(work.path()), ["main.py", "shop/cart.py"]);
    // Names that only begin alike are none.
    work.write("shop.py", b"").expect("a file");

    work.put(&[("shop", b"3")], true).expect("a file");
    assert_eq!(files(work.path()), ["shop"]);
    assert_eq!(work.names().collect::<Vec<_>>(), ["shop"]);
}

#[test]
fn a_folder_has_a_number_of_files() {
    let parent = public();
    let home = Home::new(parent.path()).expect("a folder");
    let mut work = home.folder().expect("a folder");
    let names: Vec<_> = (0..501).map(|number| format!("a/{number}")).collect();
    let all: Vec<_> = names.iter().map(|name| (&**name, &b""[..])).collect();
    assert!(matches!(work.put(&all, false), Err(Error::Full)));
    work.put(&all[..500], false).expect("room");
    assert!(matches!(work.write("b", b""), Err(Error::Full)));
    work.write("a/7", b"new")
        .expect("it takes the place of another");
    work.put(&all[1..], true).expect("room");
    assert_eq!(files(work.path()).len(), 500);
}
