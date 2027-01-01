//! A server in the process of a test.

use std::fs::Permissions;
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Weak};
use std::thread;

use debug_sandbox_service::clock::Clock;
use debug_sandbox_service::contexts::{Contexts, Limits};
use debug_sandbox_service::files::Home;
use debug_sandbox_service::http::{Patience, Secret, serve};
use debug_sandbox_service::problems::Problems;
use debug_sandbox_service::sandbox::Spawner;
use debug_sandbox_service::tools::table::Toolbox;
use tempfile::TempDir;
use tokio::sync::oneshot;

use crate::http::Client;

/// It ends with this.
#[allow(dead_code, reason = "not all tests use all of it")]
pub struct Here {
    pub client: Client,
    /// By which its contexts grow old.
    pub clock: Clock,
    /// The service has its own folder in it.
    pub parent: TempDir,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<thread::JoinHandle<()>>,
}

#[allow(dead_code, reason = "not all tests use all of it")]
impl Here {
    pub fn start(toolboxes: &'static [Toolbox], patience: Patience, limits: Limits) -> Here {
        Here::with(toolboxes, patience, limits, Vec::new)
    }

    /// One that can run programs.
    pub fn running(toolboxes: &'static [Toolbox], spawner: Weak<Spawner>) -> Here {
        let (patience, limits) = (Patience::default(), Limits::default());
        Here::all(toolboxes, patience, limits, Vec::new, spawner)
    }

    pub fn with(
        toolboxes: &'static [Toolbox],
        patience: Patience,
        limits: Limits,
        problems: impl Fn() -> Vec<String> + Send + Sync + 'static,
    ) -> Here {
        Here::all(toolboxes, patience, limits, problems, Weak::new())
    }

    fn all(
        toolboxes: &'static [Toolbox],
        patience: Patience,
        limits: Limits,
        problems: impl Fn() -> Vec<String> + Send + Sync + 'static,
        spawner: Weak<Spawner>,
    ) -> Here {
        // The service takes no folder that others can change.
        let parent = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .expect("a folder");
        let home = Arc::new(Home::new(parent.path()).expect("a folder"));
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let secret = Secret::new().expect("a secret");
        let client = Client {
            port: listener.local_addr().expect("an address").port(),
            secret: secret.reveal().to_owned(),
        };
        let (stop, stopped) = oneshot::channel();
        let clock = Clock::default();
        let moved = clock.clone();
        let thread = thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let stop = async {
                let _ = stopped.await;
            };
            let contexts = Contexts::new(home, spawner, limits, moved);
            let problems = Problems::new(problems);
            let serving = serve(
                listener, &secret, toolboxes, contexts, problems, patience, stop,
            );
            runtime
                .expect("a runtime")
                .block_on(serving)
                .expect("served");
        });
        Here {
            client,
            clock,
            parent,
            stop: Some(stop),
            thread: Some(thread),
        }
    }

    /// Tells it to end, and does not wait.
    pub fn tell(&mut self) {
        drop(self.stop.take());
    }

    pub fn stop(&mut self) {
        self.tell();
        if let Some(thread) = self.thread.take() {
            thread.join().expect("ended well");
        }
    }

    /// A new context.
    pub fn context(&self) -> String {
        let id = crate::http::new_id();
        assert_eq!(self.client.make(&id).status, 200);
        id
    }

    /// How many folders of contexts there are.
    pub fn folders(&self) -> usize {
        let homes = std::fs::read_dir(self.parent.path()).expect("a folder");
        let all = homes
            .flatten()
            .filter_map(|home| std::fs::read_dir(home.path()).ok());
        all.flatten()
            .flatten()
            .filter(|entry| entry.path().is_dir())
            .count()
    }
}

impl Drop for Here {
    fn drop(&mut self) {
        self.stop();
    }
}
