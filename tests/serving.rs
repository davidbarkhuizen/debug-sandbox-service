//! The service as a process: the file for clients, the port, the log and the
//! end. And its limits for requests, with shorter times than it really has.

#[path = "common/here.rs"]
mod here;
#[path = "common/http.rs"]
mod http;

use std::fs::{self, Permissions};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use debug_sandbox_service::clients::Place;
use debug_sandbox_service::contexts::{ANSWER, Limits};
use debug_sandbox_service::errors::Error;
use debug_sandbox_service::http::{LARGEST, Patience, Secret};
use debug_sandbox_service::log::only_places_of_panics;
use debug_sandbox_service::tools::arguments::{Argument, Kind};
use debug_sandbox_service::tools::table::{Answer, Tool, Toolbox, Work};
use here::Here;
use http::{Client, body, new_id, read};
use serde_json::{Value, json};
use tempfile::TempDir;

const FILE: &str = "tool-servers/debug-sandbox-service.json";

/// In what a client sends. It must not come back in a log.
const MARK: &str = "marked-words";

// ---- as a process ----

/// Only one service can be in the unit of the tests at a time.
static ALONE: Mutex<()> = Mutex::new(());

struct Service {
    process: Child,
    log: BufReader<ChildStderr>,
    runtime: TempDir,
    _alone: MutexGuard<'static, ()>,
}

fn command(runtime: &Path, arguments: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_debug-sandbox-service"));
    command
        .arg("serve")
        .args(arguments)
        .env("XDG_RUNTIME_DIR", runtime)
        .env_remove("RUNTIME_DIRECTORY")
        .env_remove("CACHE_DIRECTORY")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    command
}

impl Service {
    /// `None` if there can be no service here, as it needs a control group.
    fn start(arguments: &[&str], input: Stdio) -> Option<Service> {
        if std::env::var_os("NEEDS_GROUPS").is_none() {
            assert!(std::env::var_os("CI").is_none(), "not in a unit");
            eprintln!("SKIPPED: no control group. tests/run.sh has one");
            return None;
        }
        let alone = ALONE.lock().unwrap_or_else(|broken| broken.into_inner());
        let runtime = tempfile::tempdir().expect("a folder");
        let mut command = command(runtime.path(), arguments);
        let mut process = command.stdin(input).spawn().expect("the service");
        let mut log = BufReader::new(process.stderr.take().expect("a pipe"));
        let mut first = String::new();
        log.read_line(&mut first).expect("the first line");
        assert!(first.contains(" at http://127.0.0.1:"), "{first}");
        Some(Service {
            process,
            log,
            runtime,
            _alone: alone,
        })
    }

    fn file(&self) -> PathBuf {
        self.runtime.path().join(FILE)
    }

    fn client(&self) -> Client {
        Client::from_file(&fs::read_to_string(self.file()).expect("the file"))
    }

    /// Ends it by `SIGTERM`, and gives the rest of its log.
    fn end(&mut self) -> String {
        let id = rustix::process::Pid::from_child(&self.process);
        rustix::process::kill_process(id, rustix::process::Signal::TERM).expect("running");
        let mut rest = String::new();
        self.log.read_to_string(&mut rest).expect("UTF-8");
        assert!(self.process.wait().expect("ended").success(), "{rest}");
        rest
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        // By `SIGTERM`, as a service that is killed leaves its folder to the next
        // one, and there may be none.
        let id = rustix::process::Pid::from_child(&self.process);
        if let Ok(None) = self.process.try_wait() {
            let _ = rustix::process::kill_process(id, rustix::process::Signal::TERM);
        }
        let _ = self.process.wait();
    }
}

/// Starts a service that has to fail, and gives what it said.
fn fails(mut command: Command) -> String {
    let mut process = command.spawn().expect("the service");
    let start = Instant::now();
    let status = loop {
        match process.try_wait().expect("a status") {
            Some(status) => break status,
            None if start.elapsed() < Duration::from_secs(20) => {
                thread::sleep(Duration::from_millis(5));
            }
            None => {
                let _ = process.kill();
                panic!("it runs");
            }
        }
    };
    let mut said = String::new();
    let mut log = process.stderr.take().expect("a pipe");
    log.read_to_string(&mut said).expect("UTF-8");
    assert_eq!(status.code(), Some(1), "{said}");
    said
}

#[test]
fn clients_find_it_until_it_ends() {
    let Some(mut service) = Service::start(&["--port", "0"], Stdio::null()) else {
        return;
    };
    let file = service.file();
    let content: Value = serde_json::from_slice(&fs::read(&file).expect("the file")).expect("JSON");
    assert_eq!(content["interface"], 1);
    assert_eq!(content["name"], "debug-sandbox-service");
    let secret = content["secret"].as_str().expect("a secret");
    assert!(secret.len() == 64 && secret.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_eq!(content.as_object().expect("an object").len(), 4);
    let about = |path: &Path| fs::symlink_metadata(path).expect("there").mode() & 0o7777;
    assert_eq!(about(&file), 0o600);
    assert_eq!(about(file.parent().expect("a folder")), 0o700);
    let client = service.client();
    client.check_address();
    let info = client.get("/v1/info");
    assert_eq!(info.status, 200);
    assert_eq!(info.body["name"], "debug-sandbox-service");

    service.end();
    let left = fs::read_dir(file.parent().expect("a folder")).expect("a folder");
    assert_eq!(left.count(), 0);

    // Another start, another secret.
    drop(service);
    let service = Service::start(&["--port", "0"], Stdio::null()).expect("as before");
    assert_ne!(service.client().secret, client.secret);
}

#[test]
fn the_log_has_nothing_of_a_client() {
    let Some(mut service) = Service::start(&["--port", "0"], Stdio::null()) else {
        return;
    };
    let client = service.client();
    let context = new_id();
    assert_eq!(client.make(&context).status, 200);
    let call = json!({
        "arguments": { MARK: MARK },
        "context": context,
        "request_id": new_id(),
        "email": MARK,
    });
    let body = call.to_string();
    client.post(&format!("/v1/tools/{MARK}"), &body);
    client.post(&format!("/v1/tools/{MARK}"), MARK);
    client.get(&format!("/{MARK}?{MARK}"));
    let mut stranger = client.clone();
    stranger.secret = MARK.repeat(6);
    for _ in 0..50 {
        stranger.get("/v1/info");
    }
    let page = format!("{}Origin: https://{MARK}\r\n", client.headers());
    client.send("GET /v1/info", &page, b"").expect("an answer");

    let log = service.end();
    assert!(
        !log.contains(MARK) && !log.contains(&client.secret),
        "{log}"
    );
    assert_eq!(log.matches("?: no_such_tool").count(), 1, "{log}");
    assert_eq!(log.matches("?: invalid_request").count(), 1, "{log}");
    // Once for the first, and once at the end, as less than a minute has passed.
    let refused: Vec<_> = log
        .lines()
        .filter(|line| line.starts_with("refused: "))
        .collect();
    assert!(refused.len() <= 2, "{log}");
    let number = |line: &&str, place| line.split(' ').nth(place).and_then(|n| n.parse().ok());
    let sum = |place| {
        refused
            .iter()
            .map(|line| number(line, place).unwrap_or(0))
            .sum::<u32>()
    };
    assert_eq!((sum(1), sum(6)), (50, 1), "{log}");
}

/// Not a test, but a mistake of the service, as a process of its own.
#[test]
#[ignore = "another test starts it"]
fn a_mistake() {
    only_places_of_panics();
    panic!("{MARK}");
}

#[test]
fn of_a_mistake_only_the_place_is_logged() {
    let tests = std::env::current_exe().expect("this program");
    let result = Command::new(tests)
        .args(["--exact", "a_mistake", "--ignored", "--nocapture"])
        .output()
        .expect("started");
    let (out, log) = (
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr),
    );
    assert!(log.contains("panic at tests/serving.rs:"), "{log}");
    assert!(!log.contains(MARK) && !out.contains(MARK), "{out}{log}");
}

#[test]
fn another_service_leaves_the_first_alone() {
    let Some(mut service) = Service::start(&["--port", "0"], Stdio::null()) else {
        return;
    };
    let client = service.client();
    let port = client.port.to_string();
    let said = fails(command(service.runtime.path(), &["--port", &port]));
    assert!(said.contains(&format!("cannot use port {port}")), "{said}");
    assert_eq!(service.client().secret, client.secret);

    // The file of another one is not deleted.
    fs::write(service.file(), "another").expect("written");
    service.end();
    assert_eq!(
        fs::read_to_string(service.file()).expect("still there"),
        "another"
    );
}

#[test]
fn it_takes_the_port_that_it_is_given() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("an address").port();
    let Some(service) = Service::start(&[], OwnedFd::from(listener).into()) else {
        return;
    };
    assert_eq!(service.client().port, port);
    assert_eq!(service.client().get("/v1/info").status, 200);
}

#[test]
fn it_takes_no_port_that_others_could_reach() {
    let runtime = tempfile::tempdir().expect("a folder");
    let any = TcpListener::bind("0.0.0.0:0").expect("a port");
    let six = TcpListener::bind("[::1]:0").map(OwnedFd::from);
    let path = UnixListener::bind(runtime.path().join("socket")).expect("a socket");
    let given = [Ok(OwnedFd::from(any)), six, Ok(OwnedFd::from(path))];
    // There may be no IPv6 here.
    for given in given.into_iter().flatten() {
        let mut command = command(runtime.path(), &[]);
        command.stdin(given);
        let said = fails(command);
        assert!(said.contains("no port on 127.0.0.1"), "{said}");
    }
    let here = TcpListener::bind("127.0.0.1:0").expect("a port");
    let mut command = command(runtime.path(), &["--port", "1"]);
    command.stdin(OwnedFd::from(here));
    assert!(fails(command).contains("--port has no use"));
}

#[test]
fn a_folder_that_others_can_use_is_refused() {
    let runtime = tempfile::tempdir().expect("a folder");
    let folder = runtime.path().join("tool-servers");
    fs::create_dir(&folder).expect("made");
    for mode in [0o777, 0o750, 0o701] {
        fs::set_permissions(&folder, Permissions::from_mode(mode)).expect("changed");
        let said = fails(command(runtime.path(), &["--port", "0"]));
        assert!(said.contains("with mode 700"), "{said}");
    }
    // A link to a good one.
    fs::set_permissions(&folder, Permissions::from_mode(0o700)).expect("changed");
    fs::rename(&folder, runtime.path().join("other")).expect("renamed");
    std::os::unix::fs::symlink("other", &folder).expect("linked");
    let said = fails(command(runtime.path(), &["--port", "0"]));
    assert!(said.contains("with mode 700"), "{said}");

    let mut nowhere = command(runtime.path(), &["--port", "0"]);
    nowhere.env_remove("XDG_RUNTIME_DIR");
    assert!(fails(nowhere).contains("XDG_RUNTIME_DIR is not set"));
}

#[test]
fn the_file_of_the_system_is_for_one_group() {
    let secret = Secret::new().expect("a secret");
    let folder = tempfile::tempdir().expect("a folder");
    let change = |mode| fs::set_permissions(folder.path(), Permissions::from_mode(mode));
    change(0o777).expect("changed");
    let refused = Place::of_system(folder.path(), "root").expect_err("others can change it");
    assert!(
        refused.to_string().contains("others can change"),
        "{refused}"
    );
    change(0o755).expect("changed");
    let refused = Place::of_system(folder.path(), "no-such-group").expect_err("no group");
    assert!(refused.to_string().contains("no group"), "{refused}");

    // The account's own group, as a test has no other for sure.
    let own = rustix::process::getegid().as_raw();
    let groups = fs::read_to_string("/etc/group").expect("the groups");
    let name = groups.lines().find_map(|line| {
        let fields: Vec<_> = line.split(':').collect();
        (fields[2] == own.to_string()).then(|| fields[0].to_owned())
    });
    let place = Place::of_system(folder.path(), &name.expect("a name")).expect("a place");
    let announced = place.announce(7391, &secret).expect("written");
    let file = folder.path().join("service.json");
    let about = fs::symlink_metadata(&file).expect("there");
    assert_eq!((about.mode() & 0o7777, about.gid()), (0o640, own));
    let client = Client::from_file(&fs::read_to_string(&file).expect("the file"));
    assert_eq!(client.port, 7391);
    assert!(client.secret == secret.reveal());
    drop(announced);
    assert_eq!(fs::read_dir(folder.path()).expect("a folder").count(), 0);

    if own != 0 && !rustix::process::geteuid().is_root() {
        let place = Place::of_system(folder.path(), "root").expect("a place");
        let refused = place
            .announce(7391, &secret)
            .err()
            .expect("not in this group");
        assert!(
            refused.to_string().contains("not in the group"),
            "{refused}"
        );
        assert!(!file.exists());
    }
}

// ---- limits for requests ----

const TOOLBOXES: &[Toolbox] = &[Toolbox {
    name: "trial",
    purpose: "Only for the tests",
    tools: &[
        tool("size", |work| {
            Ok(Answer {
                text: match work.arguments.text("text") {
                    Some(text) => text.len().to_string(),
                    None => "nothing".into(),
                },
                ..Answer::default()
            })
        }),
        tool("large", |_| {
            Ok(Answer {
                text: "x".repeat(ANSWER - 1_000),
                ..Answer::default()
            })
        }),
        tool("huge", |_| {
            Ok(Answer {
                text: "x".repeat(ANSWER),
                ..Answer::default()
            })
        }),
        tool("refuse", |_| {
            Err(Error {
                detail: Some("more for the user".into()),
                ..Error::new(422, "not_today", "ask tomorrow")
            })
        }),
        tool("panic", |work| panic!("{:?}", work.arguments)),
    ],
}];

const fn argument(name: &'static str, kind: Kind) -> Argument {
    Argument {
        name,
        description: "For a test",
        kind,
        required: false,
    }
}

const ARGUMENTS: &[Argument] = &[argument("text", Kind::Text(LARGEST))];

const fn tool(name: &'static str, call: fn(&mut Work) -> Result<Answer, Error>) -> Tool {
    Tool {
        name,
        description: "For a test",
        arguments: ARGUMENTS,
        runs: true,
        job: false,
        needs: &[],
        seconds: 1,
        call,
    }
}

const SHORT: Patience = Patience {
    head: Duration::from_millis(500),
    body: Duration::from_secs(1),
    connection: Duration::from_secs(2),
    refused: Duration::from_secs(60),
    old: Duration::from_secs(60),
    problems: Duration::from_secs(60),
};

/// That of the service, for what needs its time on a busy machine.
fn long() -> Patience {
    Patience::default()
}

fn start(patience: Patience) -> Here {
    Here::start(TOOLBOXES, patience, Limits::default())
}

#[test]
fn a_call_has_an_answer_or_an_error() {
    let here = start(long());
    let context = here.context();
    let call = |tool: &str| here.client.call(tool, &context, &new_id(), &json!({}));
    let size = call("size");
    assert_eq!(
        (size.status, size.body),
        (200, json!({ "text": "nothing" }))
    );
    let refused = call("refuse");
    assert_eq!(refused.status, 422);
    let error =
        json!({ "code": "not_today", "message": "ask tomorrow", "detail": "more for the user" });
    assert_eq!(refused.body, json!({ "error": error }));
    // The service goes on after a mistake of its own.
    assert_eq!(call("panic").error(), (500, "internal"));
    assert_eq!(call("large").status, 200);
    assert_eq!(call("huge").error(), (500, "internal"));
    assert_eq!(call("size").status, 200);
}

#[test]
fn problems_are_looked_for_again() {
    let looks = Arc::new(AtomicU32::new(0));
    let count = looks.clone();
    let patience = Patience {
        problems: Duration::from_millis(100),
        ..long()
    };
    let here = Here::with(TOOLBOXES, patience, Limits::default(), move || {
        vec![format!("look {}", count.fetch_add(1, Ordering::Relaxed))]
    });
    let problems = || here.client.get("/v1/info").body["problems"].clone();
    // Asking does not look.
    for _ in 0..20 {
        problems();
    }
    assert!(looks.load(Ordering::Relaxed) < 20);
    let start = Instant::now();
    while problems() == json!(["look 0"]) {
        assert!(start.elapsed() < Duration::from_secs(20), "not again");
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_service_says_what_is_wrong_here() {
    let Some(service) = Service::start(&["--port", "0"], Stdio::null()) else {
        return;
    };
    let problems = service.client().get("/v1/info").body["problems"].clone();
    let has = |word: &str| problems.to_string().contains(word);
    let read = |path| fs::read_to_string(path).unwrap_or_default();
    // The tests of sandboxes run here only if there can be one.
    let bwrap = Path::new("/usr/bin/bwrap").exists();
    assert_eq!(has("no sandbox can be made"), !bwrap, "{problems}");
    let pattern = read("/proc/sys/kernel/core_pattern");
    assert_eq!(has("core_pattern"), pattern.starts_with('|'), "{problems}");
    let scope = read("/proc/sys/kernel/yama/ptrace_scope");
    assert_eq!(
        has("ptrace_scope"),
        ["", "0\n"].contains(&&*scope),
        "{problems}"
    );
}

#[test]
fn the_largest_request_works_and_a_larger_one_does_not() {
    let here = start(long());
    let context = here.context();
    let of = |text: &str| body(&context, &new_id(), &json!({ "text": text }));
    let around = of("").len();
    for (size, good) in [(LARGEST, true), (LARGEST + 1, false)] {
        let text = "x".repeat(size - around);
        let reply = here.client.post("/v1/tools/size", of(&text));
        if good {
            assert_eq!(reply.body["text"], text.len().to_string());
        } else {
            assert_eq!(reply.error(), (413, "too_large"));
        }
    }
    let many = format!(
        r#"{{"arguments":{{"text":[{}0]}}}}"#,
        "0,".repeat(1_000_000)
    );
    assert_eq!(
        here.client.post("/v1/tools/size", many).error(),
        (413, "too_large")
    );
    // Without a length, in pieces.
    let mut stream = here.client.connect();
    let head = here.client.headers();
    write!(
        stream,
        "POST /v1/tools/size HTTP/1.1\r\n{head}Transfer-Encoding: chunked\r\n\r\n"
    )
    .expect("sent");
    let piece = vec![b'x'; 1_000_000];
    // The service takes all of it, so that the client then reads the answer.
    for _ in 0..60 {
        write!(stream, "{:x}\r\n", piece.len()).expect("sent");
        stream.write_all(&piece).expect("sent");
        write!(stream, "\r\n").expect("sent");
    }
    write!(stream, "0\r\n\r\n").expect("sent");
    assert_eq!(read(stream).expect("an answer").error(), (413, "too_large"));
}

#[test]
fn a_stranger_is_refused_before_the_body() {
    let here = start(long());
    let mut stream = here.client.connect();
    let port = here.client.port;
    let start = Instant::now();
    // The body never comes.
    write!(
        stream,
        "POST /v1/tools/size HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 20000000\r\n\r\n"
    )
    .expect("sent");
    assert_eq!(
        read(stream).expect("an answer").error(),
        (401, "unauthorized")
    );
    assert!(start.elapsed() < long().body / 4);
}

#[test]
fn a_client_that_sends_slowly_is_not_waited_for() {
    let here = start(Patience {
        connection: long().connection,
        ..SHORT
    });
    let gone = |start: Instant| start.elapsed() < Duration::from_secs(15);
    // Headers that never end, also if a little comes again and again.
    let start = Instant::now();
    let mut stream = here.client.connect();
    write!(stream, "GET /v1/info HTTP/1.1\r\n{}", here.client.headers()).expect("sent");
    while write!(stream, "X: y\r\n").is_ok() {
        assert!(gone(start), "still open");
        thread::sleep(Duration::from_millis(50));
    }
    // Nothing at all.
    let start = Instant::now();
    assert!(read(here.client.connect()).is_none_or(|reply| reply.status != 200));
    assert!(gone(start), "still open");
    // A body that never ends.
    let start = Instant::now();
    let mut stream = here.client.connect();
    let head = here.client.headers();
    write!(
        stream,
        "POST /v1/tools/size HTTP/1.1\r\n{head}Content-Length: 100\r\n\r\n{{"
    )
    .expect("sent");
    assert_eq!(read(stream).expect("an answer").error(), (408, "timeout"));
    assert!(gone(start), "still open");
    assert_eq!(here.client.get("/v1/info").status, 200);
}

#[test]
fn headers_have_a_limit() {
    let here = start(long());
    let size = |size| format!("{}X: {}\r\n", here.client.headers(), "x".repeat(size));
    let reply = here.client.send("GET /v1/info", &size(8_000), b"");
    assert_eq!(reply.expect("an answer").status, 200);
    let reply = here.client.send("GET /v1/info", &size(20_000), b"");
    assert!(reply.is_none_or(|reply| reply.status == 431));
}

#[test]
fn slow_clients_do_not_keep_others_out() {
    let here = start(SHORT);
    // More than there can be at once, and none of them says a word.
    let start = Instant::now();
    let _silent: Vec<_> = (0..250).map(|_| here.client.connect()).collect();
    assert_eq!(here.client.get("/v1/info").status, 200);
    // It had to wait for some of them to be given up.
    assert!(start.elapsed() >= SHORT.head, "{:?}", start.elapsed());
}

#[test]
fn only_some_requests_are_read_at_once() {
    let here = start(SHORT);
    let context = here.context();
    let head = here.client.headers();
    let start = Instant::now();
    let _slow: Vec<_> = (0..4)
        .map(|_| {
            let mut stream = here.client.connect();
            let first = "POST /v1/tools/size HTTP/1.1\r\n";
            write!(stream, "{first}{head}Content-Length: 100\r\n\r\n{{").expect("sent");
            stream
        })
        .collect();
    // So that they come first.
    thread::sleep(SHORT.body / 4);
    let reply = here.client.call("size", &context, &new_id(), &json!({}));
    assert_eq!(reply.status, 200);
    assert!(start.elapsed() >= SHORT.body, "{:?}", start.elapsed());
}

#[test]
fn a_client_that_does_not_take_its_answer_loses_it() {
    let here = start(SHORT);
    let head = here.client.headers();
    let mut stream = here.client.connect();
    let body = body(&here.context(), &new_id(), &json!({}));
    let length = body.len();
    write!(
        stream,
        "POST /v1/tools/large HTTP/1.1\r\n{head}Content-Length: {length}\r\n\r\n{body}"
    )
    .expect("sent");
    thread::sleep(SHORT.connection + Duration::from_secs(1));
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer);
    assert!(
        answer.starts_with(b"HTTP/1.1 200") && answer.len() < ANSWER - 1_000,
        "{}",
        answer.len()
    );
}

#[test]
fn each_connection_is_for_one_request() {
    let here = start(long());
    let mut stream = here.client.connect();
    let head = here.client.headers().replace("Connection: close\r\n", "");
    let request = format!("GET /v1/info HTTP/1.1\r\n{head}\r\n");
    let _ = stream.write_all(request.repeat(2).as_bytes());
    let mut answer = String::new();
    let _ = stream.read_to_string(&mut answer);
    assert_eq!(answer.matches("HTTP/1.1 200").count(), 1, "{answer}");
}
