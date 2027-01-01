//! Who may use the service. This is asked before anything else, so a stranger
//! does not even learn which paths there are.

use hyper::header::{AUTHORIZATION, HOST, HeaderMap, HeaderName, HeaderValue, ORIGIN};
use hyper::http::Uri;
use subtle::ConstantTimeEq;

use crate::errors::Error;
use crate::files;

/// 256 random bits, as 64 hexadecimal digits. New at each start.
//
// It has no `Debug`, so that it gets into no log by mistake.
pub struct Secret(String);

impl Secret {
    pub fn new() -> std::io::Result<Secret> {
        files::random::<32>().map(Secret)
    }

    /// Only for the file of the clients.
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

/// Why a request is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// It comes from a web page, or by a name that was made to lead here.
    Page,
    Secret,
}

impl From<Refused> for Error {
    fn from(refused: Refused) -> Error {
        match refused {
            Refused::Page => Error::new(
                403,
                "forbidden_origin",
                "this service is not for web pages, and only for 127.0.0.1 and localhost",
            ),
            Refused::Secret => Error::new(401, "unauthorized", "the secret is missing or wrong"),
        }
    }
}

pub struct Access {
    authorization: String,
    hosts: [String; 2],
}

impl Access {
    /// `port` is the one that the service listens at.
    pub fn new(secret: &Secret, port: u16) -> Access {
        Access {
            authorization: format!("Bearer {}", secret.0),
            hosts: [format!("127.0.0.1:{port}"), format!("localhost:{port}")],
        }
    }

    pub fn check(&self, uri: &Uri, headers: &HeaderMap) -> Result<(), Refused> {
        let host = only(headers, HOST).and_then(|host| host.to_str().ok());
        let is_here = host.is_some_and(|host| {
            let mut hosts = self.hosts.iter();
            hosts.any(|known| known.eq_ignore_ascii_case(host))
        });
        // A request can also have a host in its first line, as for a proxy. By the
        // rules of HTTP, that one would count.
        if headers.contains_key(ORIGIN) || !is_here || uri.authority().is_some() {
            return Err(Refused::Page);
        }
        let given = only(headers, AUTHORIZATION).map_or(&b""[..], HeaderValue::as_bytes);
        // The time that this takes says nothing of how much was right.
        if bool::from(given.ct_eq(self.authorization.as_bytes())) {
            Ok(())
        } else {
            Err(Refused::Secret)
        }
    }
}

/// The value of a header that is there once.
fn only(headers: &HeaderMap, name: HeaderName) -> Option<&HeaderValue> {
    let mut all = headers.get_all(name).iter();
    all.next().filter(|_| all.next().is_none())
}
