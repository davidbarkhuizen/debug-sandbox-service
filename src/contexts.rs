//! The states that clients make, and the calls in them: section 7 of the common
//! interface. A call goes on without its connection, and is never carried out
//! twice.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::timeout;

use crate::calls::{Calls, Id, Known, Later, Memory, Reply, gone, stopped};
use crate::errors::Error;
use crate::files::{Folder, Home};
use crate::log::log;
use crate::stop::Stop;
use crate::tools::table::{Tool, Work};

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub contexts: usize,
    /// The most bytes of the requests of all calls that run. They hold their
    /// arguments until they end, also if the client is gone.
    pub requests: usize,
    pub memory: Memory,
    /// How long a call may take to end after it was stopped.
    pub ending: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            contexts: 8,
            requests: 64_000_000,
            memory: Memory {
                time: Duration::from_secs(300),
                calls: 100_000,
                answers: 8_000_000,
            },
            ending: Duration::from_secs(5),
        }
    }
}

/// A call as a client wants it.
#[derive(Debug)]
pub struct Order {
    pub context: Id,
    pub request: Id,
    pub tool: &'static Tool,
    pub arguments: Map<String, Value>,
    /// The bytes of the whole request.
    pub size: usize,
}

#[derive(Debug)]
struct Context {
    calls: Mutex<Calls>,
    /// Locked as long as a call runs. `None` once the context has ended.
    folder: Mutex<Option<Folder>>,
}

#[derive(Debug)]
pub struct Contexts {
    home: Arc<Home>,
    limits: Limits,
    /// `None` at the end of the service.
    all: Mutex<Option<HashMap<Id, Arc<Context>>>>,
    requests: Arc<Semaphore>,
    /// Two calls with the same number want the same.
    numbers: RandomState,
}

/// What holds also if a tool has panicked, as nothing is left half done.
fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

fn busy(message: &str) -> Error {
    Error::new(429, "busy", message)
}

fn internal<T>(_: T) -> Error {
    Error::new(500, "internal", "the service made a mistake")
}

impl Contexts {
    /// The folders of the contexts are made in `home`.
    pub fn new(home: Arc<Home>, limits: Limits) -> Contexts {
        Contexts {
            home,
            limits,
            all: Mutex::new(Some(HashMap::new())),
            requests: Arc::new(Semaphore::new(limits.requests)),
            numbers: RandomState::new(),
        }
    }

    /// Makes a context, if it is not there.
    pub fn make(&self, id: Id) -> Result<(), Error> {
        let mut all = lock(&self.all);
        let all = all.as_mut().ok_or_else(|| busy("the service is ending"))?;
        if all.contains_key(&id) {
            return Ok(());
        }
        if all.len() >= self.limits.contexts {
            return Err(busy("there are too many contexts. Try again later"));
        }
        let context = Context {
            calls: Mutex::new(Calls::new(self.limits.memory)),
            folder: Mutex::new(Some(self.home.folder().map_err(internal::<io::Error>)?)),
        };
        all.insert(id, Arc::new(context));
        Ok(())
    }

    fn find(&self, id: Id) -> Result<Arc<Context>, Error> {
        let all = lock(&self.all);
        all.as_ref()
            .and_then(|all| all.get(&id))
            .cloned()
            .ok_or_else(gone)
    }

    /// Begins a call, or finds the one that it repeats. Whether somebody waits
    /// for the answer does not matter to the call.
    pub fn begin(&self, order: Order) -> Result<Known, Error> {
        self.begin_in(&self.find(order.context)?, order)
    }

    /// The context can have ended since it was found.
    fn begin_in(&self, context: &Arc<Context>, order: Order) -> Result<Known, Error> {
        let content = self.numbers.hash_one((order.tool.name, &order.arguments));
        let mut calls = lock(&context.calls);
        if let Some(known) = calls.find(order.request, content)? {
            return Ok(known);
        }
        calls.has_room(Instant::now())?;
        // Last, as a call that is known, or that cannot begin, needs none.
        let size = u32::try_from(order.size).unwrap_or(u32::MAX);
        let room = self.requests.clone().try_acquire_many_owned(size);
        let room =
            room.map_err(|_| busy("the service is busy with other large calls. Try again later"))?;
        let stop = Arc::new(Stop::new().map_err(internal)?);
        let later = calls.begin(order.request, content, stop.clone());
        let context = context.clone();
        spawn_blocking(move || context.work(order, room, &stop));
        Ok(Known::Running(later))
    }

    /// Stops a call, and waits for its end.
    pub async fn stop(&self, context: Id, request: Id) -> Result<(), Error> {
        let later = {
            let context = self.find(context)?;
            lock(&context.calls).stop(request, Instant::now())?
        };
        if let Some(later) = later {
            let end = timeout(self.limits.ending, answer_of(later)).await;
            end.map_err(|_| late())??;
        }
        Ok(())
    }

    /// Ends a context, and all that runs in it. Its files are deleted.
    pub async fn end(&self, id: Id) -> Result<(), Error> {
        let context = lock(&self.all).as_mut().and_then(|all| all.remove(&id));
        if let Some(context) = context {
            let end = timeout(self.limits.ending, context.end()).await;
            end.map_err(|_| late())?.map_err(internal)?;
        }
        Ok(())
    }

    /// Ends all contexts. No other can be made afterwards.
    pub async fn end_all(&self) {
        let all = lock(&self.all).take().unwrap_or_default();
        let ends: Vec<_> = all.into_values().map(Context::end).collect();
        let _ = timeout(self.limits.ending, async {
            for end in ends {
                let _ = end.await;
            }
        })
        .await;
    }
}

fn late() -> Error {
    Error::new(504, "timeout", "the call was stopped, and is still ending")
}

/// The answer of a call, once it is there.
pub async fn wait(known: Known) -> Result<Reply, Error> {
    match known {
        Known::Over(reply) => Ok(reply),
        Known::Running(later) => answer_of(later).await,
    }
}

async fn answer_of(mut later: Later) -> Result<Reply, Error> {
    let reply = later.wait_for(Option::is_some).await.map_err(internal)?;
    reply.clone().ok_or_else(|| internal(()))
}

impl Context {
    /// Does the work of a call, on a thread of its own.
    fn work(&self, order: Order, room: OwnedSemaphorePermit, stop: &Stop) {
        let start = Instant::now();
        let result = match lock(&self.folder).as_mut() {
            // The context ended before this began.
            None => Err(stopped()),
            Some(folder) => {
                let mut work = Work {
                    arguments: &order.arguments,
                    folder,
                    stop,
                };
                let result = catch_unwind(AssertUnwindSafe(|| (order.tool.call)(&mut work)));
                result.unwrap_or_else(|_| Err(internal(())))
            }
        };
        // What it did until then is no whole answer.
        let result = if stop.is_asked() {
            Err(stopped())
        } else {
            result
        };
        let code = result.as_ref().map_or_else(|error| error.code, |_| "ok");
        let seconds = start.elapsed().as_secs_f32();
        log(format_args!("{}: {code}, {seconds:.1} s", order.tool.name));
        let reply = Reply::from(result.map(|answer| answer.to_json()));
        // Before the client hears of it, and sends the next call.
        drop(order);
        drop(room);
        lock(&self.calls).end(reply, Instant::now());
    }

    /// Stops what runs, and deletes the files as soon as that has ended.
    fn end(self: Arc<Self>) -> JoinHandle<()> {
        lock(&self.calls).close();
        spawn_blocking(move || {
            // Waits for the call.
            drop(lock(&self.folder).take());
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    use serde_json::json;

    use super::*;
    use crate::tools::table::Answer;

    const TOOL: Tool = Tool {
        name: "trial",
        description: "For a test",
        arguments: || json!({}),
        required: &[],
        runs: true,
        seconds: 1,
        call: |_| Ok(Answer::default()),
    };

    fn order(request: Id) -> Order {
        Order {
            context: 1,
            request,
            tool: &TOOL,
            arguments: Map::new(),
            size: 1,
        }
    }

    #[test]
    fn a_context_that_ends_after_it_was_found_takes_no_call() {
        let parent = tempfile::tempdir().expect("a folder");
        let mode = Permissions::from_mode(0o700);
        std::fs::set_permissions(parent.path(), mode).expect("changed");
        let home = Arc::new(Home::new(parent.path()).expect("a folder"));
        let contexts = Contexts::new(home, Limits::default());
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        let runtime = runtime.expect("a runtime");
        let _inside = runtime.enter();
        contexts.make(1).expect("made");
        let context = contexts.find(1).expect("there");
        let before = contexts.begin_in(&context, order(1)).expect("begun");
        runtime.block_on(wait(before)).expect("an answer");

        // As long as this is locked, the end cannot delete the files. So nothing
        // but what is tried here keeps a call from beginning.
        let folder = lock(&context.folder);
        let end = context.clone().end();
        let late = contexts.begin_in(&context, order(2));
        assert_eq!(
            late.map_err(|error| error.code).err(),
            Some("no_such_context")
        );
        // One that was carried out has its answer still.
        let again = contexts.begin_in(&context, order(1));
        assert!(matches!(again, Ok(Known::Over(_))), "{again:?}");
        assert!(folder.is_some());
        drop(folder);
        runtime.block_on(end).expect("ended");
        assert!(lock(&context.folder).is_none());
    }
}
