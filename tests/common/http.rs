//! A client for the tests, which can also send what no good client does.
//! Not each of them needs all of it.
#![allow(dead_code)]

use std::fs;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub struct Client {
    pub port: u16,
    pub secret: String,
}

#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    /// Small letters only.
    pub head: String,
    pub body: Value,
}

impl Reply {
    /// The status and the code of an error.
    pub fn error(&self) -> (u16, &str) {
        (
            self.status,
            self.body["error"]["code"].as_str().unwrap_or_default(),
        )
    }
}

impl Client {
    /// From the file by which clients find a server.
    pub fn from_file(content: &str) -> Client {
        let file: Value = serde_json::from_str(content).expect("JSON");
        let address = file["address"].as_str().expect("an address");
        let port = address
            .strip_prefix("http://127.0.0.1:")
            .expect("this machine");
        Client {
            port: port.parse().expect("a port"),
            secret: file["secret"].as_str().expect("a secret").to_owned(),
        }
    }

    /// The port is open on `127.0.0.1`, and on no other address.
    pub fn check_address(&self) {
        let port = format!(":{:04X}", self.port);
        let mut found = Vec::new();
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            let table = fs::read_to_string(table).unwrap_or_default();
            for line in table.lines().skip(1) {
                let fields: Vec<_> = line.split_whitespace().collect();
                if fields[1].ends_with(&port) && fields[3] == "0A" {
                    found.push(fields[1].to_owned());
                }
            }
        }
        assert_eq!(found, [format!("0100007F{port}")]);
    }

    pub fn connect(&self) -> TcpStream {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).expect("connected");
        let limit = Some(Duration::from_secs(30));
        stream.set_read_timeout(limit).expect("a limit");
        stream.set_write_timeout(limit).expect("a limit");
        stream
    }

    /// The headers that every request needs, each with a line end.
    pub fn headers(&self) -> String {
        let Client { port, secret } = self;
        format!("Host: 127.0.0.1:{port}\r\nAuthorization: Bearer {secret}\r\nConnection: close\r\n")
    }

    /// `first` is such as `GET /v1/info`. `None` if there is no answer.
    pub fn send(&self, first: &str, headers: &str, body: &[u8]) -> Option<Reply> {
        let mut stream = self.connect();
        let length = body.len();
        let head = format!("{first} HTTP/1.1\r\n{headers}Content-Length: {length}\r\n\r\n");
        // The server can have answered before it has read all.
        let _ = stream
            .write_all(head.as_bytes())
            .and_then(|()| stream.write_all(body));
        read(stream)
    }

    pub fn get(&self, path: &str) -> Reply {
        let reply = self.send(&format!("GET {path}"), &self.headers(), b"");
        reply.expect("an answer")
    }

    pub fn make(&self, context: &str) -> Reply {
        let first = format!("PUT /v1/contexts/{context}");
        self.send(&first, &self.headers(), b"").expect("an answer")
    }

    pub fn delete(&self, context: &str) -> Reply {
        let first = format!("DELETE /v1/contexts/{context}");
        self.send(&first, &self.headers(), b"").expect("an answer")
    }

    pub fn stop(&self, context: &str, request: &str) -> Reply {
        let body = json!({ "request_id": request }).to_string();
        self.post(&format!("/v1/contexts/{context}/stop"), body)
    }

    pub fn call(&self, tool: &str, context: &str, request: &str, arguments: &Value) -> Reply {
        self.post(
            &format!("/v1/tools/{tool}"),
            body(context, request, arguments),
        )
    }

    pub fn post(&self, path: &str, body: impl AsRef<[u8]>) -> Reply {
        let reply = self.send(&format!("POST {path}"), &self.headers(), body.as_ref());
        reply.expect("an answer")
    }
}

/// A name that no other context or call of this program has.
pub fn new_id() -> String {
    static LAST: AtomicU64 = AtomicU64::new(0);
    format!("{:032x}", LAST.fetch_add(1, Ordering::Relaxed) + 1)
}

/// The body of a call.
pub fn body(context: &str, request: &str, arguments: &Value) -> String {
    json!({ "arguments": arguments, "context": context, "request_id": request }).to_string()
}

/// Reads an answer up to the end of the connection.
pub fn read(mut stream: TcpStream) -> Option<Reply> {
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    let answer = String::from_utf8(answer).expect("UTF-8");
    let (head, body) = answer.split_once("\r\n\r\n")?;
    Some(Reply {
        status: head.split(' ').nth(1)?.parse().ok()?,
        head: head.to_lowercase(),
        body: serde_json::from_str(body).unwrap_or_default(),
    })
}
