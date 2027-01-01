//! The end date of an SSH certificate, from its file. The SSH server answers to one
//! that is over as to any other login that it refuses, so `connect` has to say it.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

const DAY: u64 = 24 * 60 * 60;

/// How long before its end the user is told.
const SOON: u64 = 30 * DAY;

/// Certificates for clients. Those for machines have 2.
const USER: u32 = 1;

/// One for a client.
#[derive(Debug, PartialEq, Eq)]
pub struct Certificate {
    principals: Vec<String>,
    /// In seconds since 1970. It is good from the first on, and before the second.
    from: u64,
    end: u64,
}

impl Certificate {
    /// By the content of a file such as `id_ed25519-cert.pub`. `None` if that is no
    /// certificate for a client.
    pub fn read(text: &str) -> Option<Certificate> {
        let mut words = text.split_ascii_whitespace();
        let kind = words.next()?;
        let bytes = STANDARD.decode(words.next()?).ok()?;
        let mut rest = bytes.as_slice();
        if string(&mut rest)? != kind.as_bytes() {
            return None;
        }
        // The public key has another number of parts for each kind.
        let parts = match kind {
            "ssh-ed25519-cert-v01@openssh.com" => 1,
            "ssh-rsa-cert-v01@openssh.com"
            | "ecdsa-sha2-nistp256-cert-v01@openssh.com"
            | "ecdsa-sha2-nistp384-cert-v01@openssh.com"
            | "ecdsa-sha2-nistp521-cert-v01@openssh.com"
            | "sk-ssh-ed25519-cert-v01@openssh.com" => 2,
            "sk-ecdsa-sha2-nistp256-cert-v01@openssh.com" => 3,
            _ => return None,
        };
        // Before it is a random value.
        for _ in 0..=parts {
            string(&mut rest)?;
        }
        let _serial = take::<8>(&mut rest)?;
        if u32::from_be_bytes(take(&mut rest)?) != USER {
            return None;
        }
        let _id = string(&mut rest)?;
        let mut names = string(&mut rest)?;
        let mut principals = Vec::new();
        while !names.is_empty() {
            principals.push(String::from_utf8(string(&mut names)?.to_vec()).ok()?);
        }
        Some(Certificate {
            principals,
            from: u64::from_be_bytes(take(&mut rest)?),
            end: u64::from_be_bytes(take(&mut rest)?),
        })
    }

    pub fn is_for(&self, account: &str) -> bool {
        self.principals.iter().any(|name| name == account)
    }

    /// What the user has to know now, as the end of a sentence.
    fn trouble(&self, now: SystemTime) -> Option<String> {
        let now = now.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
        let now = now.as_secs();
        if now < self.from {
            return Some("does not count yet, by the clock of this computer".into());
        }
        if now >= self.end {
            return Some(format!("is over. It ended {} ago", days(now - self.end)));
        }
        let left = self.end - now;
        (left <= SOON).then(|| format!("ends in {}", days(left)))
    }
}

/// What the user has to know of the certificates in these files, which `ssh` would
/// use: of the one for `account` that lasts longest. `None` if all is well.
pub fn warning(files: &[(String, String)], account: &str, now: SystemTime) -> Option<String> {
    let all = files.iter().filter_map(|(path, content)| {
        let one = Certificate::read(content).filter(|one| one.is_for(account))?;
        Some((path, one))
    });
    let Some((path, best)) = all.max_by_key(|(_, one)| one.end) else {
        return Some(format!(
            "no certificate for {account} was found beside the keys that ssh uses"
        ));
    };
    let trouble = best.trouble(now)?;
    Some(format!("the certificate {path} {trouble}"))
}

fn days(seconds: u64) -> String {
    match seconds / DAY {
        0 => "less than a day".into(),
        1 => "1 day".into(),
        days => format!("{days} days"),
    }
}

fn take<const BYTES: usize>(rest: &mut &[u8]) -> Option<[u8; BYTES]> {
    let (taken, after) = rest.split_first_chunk()?;
    *rest = after;
    Some(*taken)
}

/// Its length comes first, in 4 bytes.
fn string<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let length = u32::from_be_bytes(take(rest)?);
    let (taken, after) = rest.split_at_checked(length.try_into().ok()?)?;
    *rest = after;
    Some(taken)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIND: &str = "ssh-ed25519-cert-v01@openssh.com";

    fn part(bytes: &[u8]) -> Vec<u8> {
        let length = u32::try_from(bytes.len()).expect("short");
        [&length.to_be_bytes(), bytes].concat()
    }

    fn bytes(kind: u32, name: &str, from: u64, end: u64) -> Vec<u8> {
        of_key(KIND, 1, kind, name, from, end)
    }

    /// `parts` is how many the public key has.
    fn of_key(key: &str, parts: usize, kind: u32, name: &str, from: u64, end: u64) -> Vec<u8> {
        [
            part(key.as_bytes()),
            part(&[7; 32]),
            part(&[8; 32]).repeat(parts),
            vec![0; 8],
            kind.to_be_bytes().to_vec(),
            part(b"laptop"),
            part(&[part(b"another"), part(name.as_bytes())].concat()),
            from.to_be_bytes().to_vec(),
            end.to_be_bytes().to_vec(),
        ]
        .concat()
    }

    fn file(bytes: &[u8]) -> String {
        format!("{KIND} {} a comment\n", STANDARD.encode(bytes))
    }

    /// What is said at this day of one that counts from day 100 to day 200.
    fn at(day: f64) -> Option<String> {
        let one = file(&bytes(USER, "client", 100 * DAY, 200 * DAY));
        let now = UNIX_EPOCH + Duration::from_secs_f64(day * 86_400.0);
        warning(&[("FILE".into(), one)], "client", now)
    }

    #[test]
    fn the_end_is_told_30_days_before_and_when_it_is_there() {
        let says = |day, what: &str| {
            assert_eq!(at(day), Some(format!("the certificate FILE {what}")));
        };
        says(99.9, "does not count yet, by the clock of this computer");
        assert_eq!(at(100.0), None);
        assert_eq!(at(169.9), None);
        says(170.0, "ends in 30 days");
        says(170.5, "ends in 29 days");
        says(198.5, "ends in 1 day");
        says(199.5, "ends in less than a day");
        says(200.0, "is over. It ended less than a day ago");
        says(203.5, "is over. It ended 3 days ago");
    }

    #[test]
    fn the_one_for_the_account_that_lasts_longest_counts() {
        let now = UNIX_EPOCH + Duration::from_secs(150 * DAY);
        let one = |path: &str, kind, name, end| {
            let content = file(&bytes(kind, name, 0, end * DAY));
            (path.to_owned(), content)
        };
        let none = "no certificate for client was found beside the keys that ssh uses";
        let mut files = vec![
            ("a key".into(), "ssh-ed25519 AAAA".into()),
            one("another account", USER, "client-2", 900),
            one("a machine", 2, "client", 900),
        ];
        assert_eq!(warning(&files, "client", now).as_deref(), Some(none));
        files.push(one("old", USER, "client", 149));
        let old = "the certificate old is over. It ended 1 day ago";
        assert_eq!(warning(&files, "client", now).as_deref(), Some(old));
        files.push(one("new", USER, "client", 181));
        files.push(one("older", USER, "client", 148));
        assert_eq!(warning(&files, "client", now), None);
    }

    /// `tests/connect.rs` tries the others, as `ssh-keygen` makes them.
    #[test]
    fn keys_on_hardware_have_certificates_too() {
        for (key, parts) in [
            ("sk-ssh-ed25519-cert-v01@openssh.com", 2),
            ("sk-ecdsa-sha2-nistp256-cert-v01@openssh.com", 3),
        ] {
            let bytes = of_key(key, parts, USER, "client", 1, 2);
            let one = Certificate::read(&format!("{key} {}", STANDARD.encode(bytes)));
            let one = one.expect("a certificate");
            assert!(one.is_for("client") && (one.from, one.end) == (1, 2));
        }
    }

    #[test]
    fn what_is_cut_off_or_changed_is_no_certificate() {
        let whole = bytes(USER, "client", 1, 2);
        assert!(Certificate::read(&file(&whole)).is_some());
        for length in 0..whole.len() {
            assert_eq!(Certificate::read(&file(&whole[..length])), None, "{length}");
        }
        let mut long = whole.clone();
        // The random value would be longer than all there is.
        long[4 + KIND.len()] = 0xff;
        for wrong in [&file(&long), "", KIND, "ssh-ed25519-cert-v01@openssh.com %"] {
            assert_eq!(Certificate::read(wrong), None, "{wrong}");
        }
        let other = file(&whole).replacen("ssh-ed25519", "ssh-rsa", 1);
        assert_eq!(Certificate::read(&other), None);
    }
}
