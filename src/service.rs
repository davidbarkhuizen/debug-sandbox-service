//! What a running service has, and how it ends.

use std::io;
use std::net::{Ipv4Addr, TcpListener};
use std::os::fd::AsFd;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rustix::net::sockopt::socket_acceptconn;
use signal_hook::consts::{SIGINT, SIGTERM};
use signal_hook::iterator::Signals;

use crate::VERSION;
use crate::clients::Place;
use crate::clock::Clock;
use crate::contexts::{Contexts, Limits};
use crate::files::Home;
use crate::http::{self, Patience, Secret};
use crate::log::{log, only_places_of_panics};
use crate::problems::{Machine, Problems, is_installed};
use crate::sandbox::groups::{self, Groups};
use crate::sandbox::{BWRAP, Ended, Kind, Order, Spawner};
use crate::tools::table::{NAME, TOOLBOXES};

/// When this is dropped, all sandboxes end, and then the folder is deleted. If
/// the service is killed, the next one does both at its start.
#[derive(Debug)]
pub struct Service {
    // The order counts: no program may run any more when its folder goes.
    pub spawner: Arc<Spawner>,
    pub home: Arc<Home>,
}

impl Service {
    /// `parent` is for the folder of the service: see [`Home::new`]. `starter` is
    /// for [`Spawner::new`].
    pub fn start(parent: &Path, starter: &Path) -> io::Result<Service> {
        // What an earlier service left running ends first, as it can still use
        // the folder that is deleted next.
        let groups = Groups::new("work", groups::Limits::of_machine()?)?;
        let home = Arc::new(Home::new(parent)?);
        let spawner = Arc::new(Spawner::new(Path::new(BWRAP), starter, groups)?);
        Ok(Service { spawner, home })
    }
}

/// `SIGTERM`, and `Ctrl+C`.
#[derive(Debug)]
pub struct Ending(Signals);

impl Ending {
    /// From now on, these signals do not end the service by themselves. So this
    /// comes before there is anything to clean up.
    pub fn new() -> io::Result<Ending> {
        Signals::new([SIGTERM, SIGINT]).map(Ending)
    }

    /// Waits for one of them.
    pub fn wait(mut self) {
        self.0.forever().next();
    }
}

/// The port, unless another one is set.
pub const PORT: u16 = 7391;

/// Runs the service until it is told to end. `port` is for a service that opens
/// it itself.
pub fn serve(port: Option<u16>) -> io::Result<()> {
    let ending = Ending::new()?;
    only_places_of_panics();
    // First what fails if another service runs already, and changes nothing.
    let listener = listener(port)?;
    let port = listener.local_addr()?.port();
    let place = Place::find()?;
    // systemd sets this for the unit of the system.
    let parent = std::env::var_os("CACHE_DIRECTORY").unwrap_or("/var/tmp".into());
    let service = Service::start(Path::new(&parent), Path::new("/proc/self/exe"))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()?;

    // Clients find the service only when this is known.
    let (spawner, home) = (Arc::downgrade(&service.spawner), service.home.clone());
    // Without it, the service is ending, and nobody asks any more.
    let problems = Problems::new(move || {
        let spawner = spawner.upgrade();
        spawner.map_or_else(Vec::new, |spawner| problems_here(&spawner, &home))
    });

    let secret = Secret::new()?;
    let announced = place.announce(port, &secret)?;
    log(format_args!("{NAME} {VERSION} at http://127.0.0.1:{port}"));
    let (send, ended) = tokio::sync::oneshot::channel();
    thread::Builder::new().spawn(move || {
        ending.wait();
        let _ = send.send(());
    })?;
    let stop = async {
        let _ = ended.await;
        // First, so that no client finds a service that ends.
        drop(announced);
    };
    let patience = Patience::default();
    let contexts = Contexts::new(
        service.home.clone(),
        Arc::downgrade(&service.spawner),
        Limits::default(),
        Clock::default(),
    );
    let serving = http::serve(
        listener, &secret, TOOLBOXES, contexts, problems, patience, stop,
    );
    let result = runtime.block_on(serving);
    // All contexts have ended, or never will by themselves.
    runtime.shutdown_timeout(Duration::from_secs(1));
    drop(service);
    result
}

/// What does not work, or not well, on this machine.
pub fn problems_here(spawner: &Spawner, home: &Home) -> Vec<String> {
    let works = try_sandbox(spawner, home);
    if let Err(why) = &works {
        log(format_args!("no sandbox can be made: {why}"));
    }
    Machine::look(works.is_ok()).problems(TOOLBOXES, is_installed)
}

/// Whether a program of the system runs in a sandbox. If not, this says why, in
/// words of the service, of `bwrap` or of Linux.
fn try_sandbox(spawner: &Spawner, home: &Home) -> Result<(), String> {
    let folder = home.folder().map_err(|error| error.to_string())?;
    let order = Order {
        work: folder.path().to_owned(),
        program: "/usr/bin/true".into(),
        arguments: Vec::new(),
        environment: Vec::new(),
        limits: groups::Limits::ONE,
        kind: Kind::Program,
    };
    let sandbox = spawner.start(order).map_err(|error| error.to_string())?;
    match sandbox.run(b"", Duration::from_secs(10)) {
        Ok(outcome) if outcome.ended == Ended::Exit(0) => Ok(()),
        Ok(outcome) => Err(format!(
            "a program in the sandbox ended: {:?}",
            outcome.ended
        )),
        Err(error) => Err(error.to_string()),
    }
}

/// The port on `127.0.0.1`. No setting leads to another address.
///
/// In the unit of the system, the service has no network, and systemd passes the
/// port on as the standard input. Otherwise it opens it itself.
fn listener(port: Option<u16>) -> io::Result<TcpListener> {
    let input = io::stdin();
    // An error if it is no socket.
    if socket_acceptconn(&input) != Ok(true) {
        let port = port.unwrap_or(PORT);
        return TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .map_err(|error| io::Error::other(format!("cannot use port {port}: {error}")));
    }
    if port.is_some() {
        return Err(io::Error::other(
            "the port is the standard input, so --port has no use",
        ));
    }
    let listener = TcpListener::from(input.as_fd().try_clone_to_owned()?);
    match listener.local_addr() {
        Ok(address) if address.ip() == Ipv4Addr::LOCALHOST => Ok(listener),
        _ => Err(io::Error::other(
            "the standard input is no port on 127.0.0.1",
        )),
    }
}
