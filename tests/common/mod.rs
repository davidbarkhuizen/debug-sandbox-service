//! What several tests need.

use std::path::PathBuf;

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
