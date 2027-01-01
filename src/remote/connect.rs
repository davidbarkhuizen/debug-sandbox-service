//! Runs on the client's machine, and makes a service on another one look like one
//! here: its port is passed on by `ssh`, and its file is written, as long as it can
//! be reached.
//!
//! What comes from the other machine is not trusted. `docs/spec.md` describes the
//! lines that it sends.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use super::LONGEST;
use super::certificate;
use super::shown::Shown;
use super::ssh::{Event, Running, clean};
pub use super::ssh::{Ssh, with_parent};
use crate::clients::runtime_of_user;
use crate::clock::Clock;
use crate::files::is_name;
use crate::log::{log, only_places_of_panics};
use crate::service::PORT;
use crate::stop::Stop;
use crate::tools::table::{INTERFACE, NAME};

/// The account on the other machine that can do nothing but this, and the name in the
/// certificates that the SSH server takes for it.
pub const ACCOUNT: &str = "sandbox-client";

/// How often it is looked whether the file is still there. Another program could
/// have put its own in the place, and have ended since.
pub const EVERY: Duration = Duration::from_secs(1);

/// For the login and the first line. `ssh` has limits of its own, but not for a
/// server that says nothing, and not for a question of `ssh-agent`.
const FIRST: Duration = Duration::from_secs(30);

/// How often the dates of the certificates are looked at.
const DATES: Duration = Duration::from_secs(60 * 60);

/// The longest pause between two tries.
const PAUSE: Duration = Duration::from_secs(60);

/// The most lines in a minute. `access` writes two in a second at most.
const LINES: usize = 200;

/// What the command line says.
#[derive(Debug, PartialEq, Eq)]
pub struct Options {
    port: u16,
    account: String,
    config: Option<PathBuf>,
    machine: String,
}

impl Options {
    /// `None` if something is wrong. Names have no more than letters, digits, `.`,
    /// `_` and `-`, so that `ssh` cannot take them for something else.
    pub fn read(arguments: &[OsString]) -> Option<Options> {
        let name = |text: &OsString| {
            text.to_str()
                .filter(|text| is_name(text))
                .map(str::to_owned)
        };
        let (machine, options) = arguments.split_last()?;
        let mut read = Options {
            port: PORT,
            account: ACCOUNT.into(),
            config: None,
            machine: name(machine)?,
        };
        for option in options.chunks(2) {
            let [option, value] = option else {
                return None;
            };
            match option.to_str()? {
                // Others would need the rights of an administrator.
                "--port" => {
                    read.port = value.to_str()?.parse().ok().filter(|port| *port >= 1024)?;
                }
                "--account" => read.account = name(value)?,
                "--config" => read.config = Some(value.into()),
                _ => return None,
            }
        }
        Some(read)
    }
}

/// The command `connect`. It ends by `SIGTERM`, by `Ctrl+C`, and with its terminal.
pub fn main(options: Options) -> io::Result<()> {
    let stop = Arc::new(Stop::new()?);
    let mut signals = Signals::new([SIGTERM, SIGINT, SIGHUP])?;
    only_places_of_panics();
    let asked = stop.clone();
    thread::Builder::new().spawn(move || {
        signals.forever().next();
        asked.ask();
    })?;
    let connect = Connect {
        ssh: Ssh {
            program: "/usr/bin/ssh".into(),
            starter: "/proc/self/exe".into(),
            config: options.config,
            account: options.account,
            machine: options.machine,
            port: options.port,
        },
        runtime: runtime_of_user()?,
        every: EVERY,
        clock: Clock::default(),
        say: &|text| log(text),
    };
    // On this thread: `ssh` ends with the one that started it.
    connect.run(&stop)
}

pub struct Connect<'a> {
    pub ssh: Ssh,
    /// Where the folder for clients is: see [`crate::clients`].
    pub runtime: PathBuf,
    pub every: Duration,
    pub clock: Clock,
    /// For the user: what has changed.
    pub say: &'a dyn Fn(&str),
}

/// Why there is no connection any more.
enum End {
    Stopped,
    /// With what the user is told, and when the first line came.
    Lost(String, Option<Instant>),
}

impl Connect<'_> {
    /// Goes on until `stop`. An error only if it cannot begin.
    pub fn run(self, stop: &Stop) -> io::Result<()> {
        let mut shown = Shown::new(&self.runtime)?;
        let (mut told, mut pauses) = (Told::new(self.say), Pauses::default());
        while !stop.is_asked() {
            let end = self.connect(stop, &mut shown, &mut told);
            shown.delete()?;
            let End::Lost(why, since) = end? else {
                break;
            };
            let held = since.map(|since| self.clock.now() - since);
            let pause = pauses.next(held.unwrap_or_default());
            // Before it is told, as tests then move the clock.
            let end = self.clock.now() + pause;
            let (machine, seconds) = (&self.ssh.machine, pause.as_secs());
            told.say(
                "connection",
                format!("no connection to {machine}: {why}. Trying again in {seconds} s"),
            );
            while let Some(left) = end.checked_duration_since(self.clock.now()) {
                if left.is_zero() || stop.wait(left.min(self.every)) {
                    break;
                }
            }
        }
        Ok(())
    }

    /// One connection, from its beginning to its end.
    fn connect(&self, stop: &Stop, shown: &mut Shown, told: &mut Told) -> io::Result<End> {
        let lost = |why: String| Ok(End::Lost(why, None));
        let port = self.ssh.port;
        // Otherwise `ssh` would log in first, and then find out.
        if let Err(error) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
            return lost(format!(
                "port {port} of this computer cannot be used: {error}"
            ));
        }
        let certificates = match self.ssh.certificates(stop) {
            _ if stop.is_asked() => return Ok(End::Stopped),
            Ok(certificates) => certificates,
            Err(why) => return lost(why),
        };
        self.check(&certificates, told);
        let ssh = match self.ssh.start() {
            Ok(ssh) => ssh,
            Err(error) => return lost(format!("ssh cannot be started: {error}")),
        };
        self.listen(ssh, stop, shown, told)
    }

    fn check(&self, certificates: &[(String, String)], told: &mut Told) {
        let now = self.clock.today();
        match certificate::warning(certificates, ACCOUNT, now) {
            Some(warning) => told.say("certificate", warning),
            None => told.forget("certificate"),
        }
    }

    fn listen(
        &self,
        mut ssh: Running,
        stop: &Stop,
        shown: &mut Shown,
        told: &mut Told,
    ) -> io::Result<End> {
        let machine = &self.ssh.machine;
        let begun = self.clock.now();
        let mut since = None;
        let mut lines = Lines::new(self.ssh.port, begun);
        // What the file has to have now.
        let mut wanted: Option<Vec<u8>> = None;
        let (mut next_look, mut next_dates) = (begun, begun + DATES);
        let why = loop {
            let event = ssh.next(stop, self.every)?;
            let now = self.clock.now();
            let newest = match event {
                Event::Stop => {
                    shown.delete()?;
                    return Ok(End::Stopped);
                }
                Event::End => break None,
                Event::Nothing => None,
                Event::Output(piece) => match lines.add(&piece, now) {
                    Ok(line) => line,
                    Err(why) => break Some(format!("{machine} sent something wrong: {why}")),
                },
            };
            if let Some(line) = newest {
                if since.is_none() {
                    since = Some(now);
                    told.forget("ssh");
                    told.say("connection", format!("connected to {machine}"));
                }
                let content = line.secret.map(|secret| self.content(&secret));
                match (&content, line.problem) {
                    (Some(_), _) => {}
                    (None, None) => {
                        told.say("service", format!("the service does not run on {machine}"));
                    }
                    (None, Some(problem)) => {
                        told.say("service", format!("{machine} says: {}", clean(&problem)));
                    }
                }
                if content != wanted {
                    if content.is_none() {
                        shown.delete()?;
                    }
                    wanted = content;
                    self.put(wanted.as_deref(), shown, told)?;
                }
            }
            if since.is_none() && now >= begun + FIRST {
                break Some(format!("no answer within {} seconds", FIRST.as_secs()));
            }
            if now >= next_look {
                next_look = now + self.every;
                if !shown.is_there() {
                    self.put(wanted.as_deref(), shown, told)?;
                }
            }
            if now >= next_dates {
                next_dates = now + DATES;
                if let Ok(certificates) = self.ssh.certificates(stop) {
                    self.check(&certificates, told);
                }
            }
        };
        told.forget("service");
        // At once, before anything that can take time.
        shown.delete()?;
        if let Some(why) = why {
            return Ok(End::Lost(why, since));
        }
        let (status, said) = ssh.end();
        if !said.is_empty() {
            told.say("ssh", format!("ssh: {}", said.join("\nssh: ")));
        }
        let why = match reason(&said) {
            Some(reason) => format!("{status}, as {reason}"),
            None => status,
        };
        Ok(End::Lost(why, since))
    }

    fn put(&self, content: Option<&[u8]>, shown: &mut Shown, told: &mut Told) -> io::Result<()> {
        let Some(content) = content else {
            return Ok(());
        };
        let text = if shown.put(content)? {
            format!("the service on {} can be used", self.ssh.machine)
        } else {
            format!(
                "another program has written tool-servers/{NAME}.json, so that one stays. \
                 Stop the service on this computer, or delete the file if none runs"
            )
        };
        told.say("service", text);
        Ok(())
    }

    /// What clients here read. It is made anew, so that nothing else of what came
    /// gets into it.
    fn content(&self, secret: &str) -> Vec<u8> {
        let content = json!({
            "interface": INTERFACE,
            "name": NAME,
            "address": address(self.ssh.port),
            "secret": secret,
            "machine": self.ssh.machine,
        });
        content.to_string().into_bytes()
    }
}

/// What `ssh` means by its words, where they do not say it to everybody. With others
/// in a later version, only this help is missing.
fn reason(said: &[String]) -> Option<&'static str> {
    let has = |part: &str| said.iter().any(|line| line.contains(part));
    if has("Couldn't drop certificate") {
        // It was made only for keys without a certificate, which do not count here.
        Some("known_hosts has no authority that has signed for a machine of this name")
    } else if has("no matching host key type found") {
        Some("the machine has no certificate")
    } else if has("Permission denied") {
        Some(
            "the login was refused: a key with a passphrase has to be in ssh-agent, and \
              the certificate has to be right",
        )
    } else {
        None
    }
}

fn address(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// What one line of `access` says.
#[derive(Debug)]
struct Line {
    /// Of the service, if there is one.
    secret: Option<String>,
    problem: Option<String>,
}

impl Line {
    /// An error says which part is wrong, and nothing of what it has.
    fn read(line: &[u8], port: u16) -> Result<Line, &'static str> {
        let line: Value = serde_json::from_slice(line).map_err(|_| "no JSON")?;
        let line = line.as_object().ok_or("no object")?;
        let problem = match line.get("problem") {
            None => None,
            Some(Value::String(problem)) => Some(problem.clone()),
            Some(_) => return Err("problem"),
        };
        let service = match line.get("service") {
            Some(Value::Null) => {
                return Ok(Line {
                    secret: None,
                    problem,
                });
            }
            Some(Value::Object(service)) => service,
            _ => return Err("service"),
        };
        let is = |name: &str, value: Value| service.get(name) == Some(&value);
        if !is("interface", INTERFACE.into()) {
            return Err("interface");
        }
        if !is("name", NAME.into()) {
            return Err("name");
        }
        if !is("address", address(port).into()) {
            return Err("address, which has to be the port that is passed on");
        }
        let secret = service.get("secret").and_then(Value::as_str);
        let digits = |secret: &&str| {
            secret.len() == 64
                && secret
                    .bytes()
                    .all(|byte| b"0123456789abcdef".contains(&byte))
        };
        Ok(Line {
            secret: Some(secret.filter(digits).ok_or("secret")?.to_owned()),
            problem,
        })
    }
}

/// Makes lines of what arrives.
struct Lines {
    port: u16,
    begun: Vec<u8>,
    /// How many there were since then.
    count: usize,
    since: Instant,
}

impl Lines {
    fn new(port: u16, now: Instant) -> Lines {
        Lines {
            port,
            begun: Vec::new(),
            count: 0,
            since: now,
        }
    }

    /// The newest whole line, if this piece has the end of one. Older ones have to be
    /// right as well, and do not count any more.
    fn add(&mut self, piece: &[u8], now: Instant) -> Result<Option<Line>, &'static str> {
        if now - self.since >= Duration::from_secs(60) {
            (self.count, self.since) = (0, now);
        }
        let mut newest = None;
        for part in piece.split_inclusive(|byte| *byte == b'\n') {
            self.begun.extend(part);
            if self.begun.len() > LONGEST {
                return Err("a line that is too long");
            }
            if part.ends_with(b"\n") {
                self.count += 1;
                if self.count > LINES {
                    return Err("too many lines");
                }
                newest = Some(Line::read(&self.begun, self.port)?);
                self.begun.clear();
            }
        }
        Ok(newest)
    }
}

/// How long to wait before the next try: 1, 2, 4 … 60 seconds.
#[derive(Default)]
struct Pauses {
    last: Option<Duration>,
}

impl Pauses {
    /// `held` is how long there was a connection. One that always breaks soon is no
    /// reason to try more often.
    fn next(&mut self, held: Duration) -> Duration {
        let last = self.last.filter(|_| held < PAUSE);
        let next = last.map_or(Duration::from_secs(1), |last| (last * 2).min(PAUSE));
        self.last = Some(next);
        next
    }
}

/// Says each thing once, and not with every try.
struct Told<'a> {
    say: &'a dyn Fn(&str),
    last: BTreeMap<&'static str, String>,
}

impl<'a> Told<'a> {
    fn new(say: &'a dyn Fn(&str)) -> Told<'a> {
        Told {
            say,
            last: BTreeMap::new(),
        }
    }

    fn say(&mut self, about: &'static str, text: String) {
        if self.last.get(about) != Some(&text) {
            (self.say)(&text);
            self.last.insert(about, text);
        }
    }

    /// It is said again if it is so again.
    fn forget(&mut self, about: &'static str) {
        self.last.remove(about);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    #[test]
    fn pauses_double_until_a_connection_held() {
        let mut pauses = Pauses::default();
        let mut next = |held| pauses.next(Duration::from_secs(held)).as_secs();
        assert_eq!([0; 8].map(&mut next), [1, 2, 4, 8, 16, 32, 60, 60]);
        assert_eq!(next(59), 60);
        assert_eq!([60, 0, 5].map(&mut next), [1, 2, 4]);
    }

    #[test]
    fn each_thing_is_said_once_until_it_changes() {
        let said = RefCell::new(Vec::new());
        let say = |text: &str| said.borrow_mut().push(text.to_owned());
        let mut told = Told::new(&say);
        for (about, text) in [("a", "1"), ("a", "1"), ("b", "1"), ("a", "2"), ("a", "1")] {
            told.say(about, text.into());
        }
        told.forget("b");
        told.say("b", "1".into());
        told.say("a", "1".into());
        assert_eq!(*said.borrow(), ["1", "1", "2", "1", "1"]);
    }

    #[test]
    fn lines_are_whole_and_have_limits() {
        let start = Instant::now();
        let mut lines = Lines::new(7391, start);
        let mut add = |piece: &[u8]| {
            let newest = lines.add(piece, start)?;
            Ok::<_, &str>(newest.map(|line| line.problem.unwrap_or_default()))
        };
        let line = |problem: &str| {
            let line = json!({ "service": null, "problem": problem });
            format!("{line}\n").into_bytes()
        };
        let (one, two) = (line("1"), line("2"));
        assert_eq!(add(&one[..9]), Ok(None));
        assert_eq!(add(&[&one[9..], &two, b"{"].concat()), Ok(Some("2".into())));
        assert_eq!(add(&line("3")[1..]), Ok(Some("3".into())));
        // Also one that does not count any more has to be right.
        assert_eq!(add(&[b"{}\n", &two[..]].concat()), Err("service"));

        let mut lines = Lines::new(7391, start);
        let long = line(&"x".repeat(LONGEST - line("").len()));
        assert_eq!(long.len(), LONGEST);
        assert!(lines.add(&long, start).is_ok());
        assert!(lines.add(&long[..LONGEST - 1], start).is_ok());
        assert_eq!(lines.add(b"x", start).err(), None);
        assert!(lines.add(b"x", start).is_err());

        let mut lines = Lines::new(7391, start);
        let many = one.repeat(LINES);
        assert!(lines.add(&many, start).is_ok());
        let later = start + Duration::from_secs(60);
        assert!(lines.add(&many, later).is_ok());
        let soon = later + Duration::from_secs(59);
        assert_eq!(lines.add(&one, soon).err(), Some("too many lines"));
    }

    #[test]
    fn only_what_a_service_writes_is_taken() {
        let secret = "0123456789abcdef".repeat(4);
        let good = json!({ "service": {
            "address": "http://127.0.0.1:7391", "interface": 1, "name": NAME,
            "secret": secret, "later": [1],
        }, "later": {} });
        let read = |line: &Value| Line::read(line.to_string().as_bytes(), 7391);
        assert_eq!(
            read(&good).ok().and_then(|line| line.secret),
            Some(secret.clone())
        );
        let none = read(&json!({ "service": null, "problem": "a" })).ok();
        assert!(none.is_some_and(|line| line.secret.is_none() && line.problem.is_some()));

        for wrong in [json!([]), json!({}), json!({ "service": 1 })] {
            assert!(read(&wrong).is_err(), "{wrong}");
        }
        assert!(read(&json!({ "service": null, "problem": 1 })).is_err());
        assert!(Line::read(b"{\"service\":null} {}", 7391).is_err());
        for (name, value) in [
            ("interface", json!(2)),
            ("interface", json!("1")),
            ("name", json!("web-tool-service")),
            ("address", json!("http://127.0.0.1:7392")),
            ("address", json!("http://127.0.0.1:7391/")),
            ("address", json!("http://192.0.2.1:7391")),
            ("address", Value::Null),
            ("secret", json!(secret[1..])),
            ("secret", json!(format!("{}\n", &secret[1..]))),
            ("secret", json!(secret.to_uppercase())),
            ("secret", json!([secret])),
        ] {
            let mut line = good.clone();
            line["service"][name] = value;
            let why = read(&line).err().unwrap_or_else(|| panic!("{line}"));
            assert!(why.starts_with(name), "{why}");
            let fields = line["service"].as_object_mut().expect("an object");
            fields.remove(name);
            assert!(read(&line).is_err(), "{line}");
        }
    }
}
