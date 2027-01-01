//! The states that clients make, and the calls in them: section 7 of the common
//! interface. A call goes on without its connection, and is never carried out
//! twice.

use std::collections::HashMap;
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use tokio::sync::Semaphore;
use tokio::task::{JoinHandle, spawn_blocking};
use tokio::time::timeout;

use crate::calls::{Calls, Id, Known, Later, Memory, Reply, gone, stopped};
use crate::clock::Clock;
use crate::errors::Error;
use crate::files::{Folder, Home};
use crate::log::log;
use crate::problems::JOBS;
use crate::sandbox::Spawner;
use crate::stop::Stop;
use crate::tools::arguments::Arguments;
use crate::tools::table::{Tool, Work};

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub contexts: usize,
    /// If there are as many, one that was not used for so long makes room.
    pub room: Duration,
    /// One that was not used for so long ends in any case.
    pub age: Duration,
    /// Sandboxes at once.
    pub jobs: usize,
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
            room: Duration::from_secs(600),
            // As long, as a user can read for a while.
            age: Duration::from_secs(2 * 3600),
            jobs: JOBS,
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

/// The most bytes of an answer. A tool has to keep to 1,000,000 characters
/// itself, and each has at most 4 bytes.
pub const ANSWER: usize = 5_000_000;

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
    state: Mutex<Option<State>>,
}

/// What a context keeps between calls.
#[derive(Debug)]
struct State {
    folder: Folder,
    /// See [`Work::put`].
    put: Option<u32>,
}

#[derive(Debug)]
pub struct Contexts {
    home: Arc<Home>,
    /// Gone at the end of the service.
    spawner: Weak<Spawner>,
    limits: Limits,
    /// `None` at the end of the service.
    all: Mutex<Option<HashMap<Id, Arc<Context>>>>,
    requests: Arc<Semaphore>,
    jobs: Arc<Semaphore>,
    clock: Clock,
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
    pub fn new(home: Arc<Home>, spawner: Weak<Spawner>, limits: Limits, clock: Clock) -> Contexts {
        Contexts {
            home,
            spawner,
            limits,
            all: Mutex::new(Some(HashMap::new())),
            requests: Arc::new(Semaphore::new(limits.requests)),
            jobs: Arc::new(Semaphore::new(limits.jobs)),
            clock,
            numbers: RandomState::new(),
        }
    }

    /// Makes a context, if it is not there. An old one may have to go for it.
    pub fn make(&self, id: Id) -> Result<(), Error> {
        let mut all = lock(&self.all);
        let all = all.as_mut().ok_or_else(|| busy("the service is ending"))?;
        let now = self.clock.now();
        if let Some(context) = all.get(&id) {
            lock(&context.calls).use_at(now);
            return Ok(());
        }
        // First, as no other has to go if this fails.
        let folder = self.home.folder().map_err(internal::<io::Error>)?;
        if all.len() >= self.limits.contexts && !self.make_room(all, now) {
            return Err(busy("there are too many contexts. Try again later"));
        }
        let context = Context {
            calls: Mutex::new(Calls::new(self.limits.memory, now)),
            state: Mutex::new(Some(State { folder, put: None })),
        };
        all.insert(id, Arc::new(context));
        Ok(())
    }

    /// Ends the context that was not used for the longest time, if that is long
    /// enough.
    fn make_room(&self, all: &mut HashMap<Id, Arc<Context>>, now: Instant) -> bool {
        let unused = all
            .iter()
            .filter_map(|(id, context)| Some((lock(&context.calls).unused_since()?, *id)));
        let Some((_, oldest)) = unused.min() else {
            return false;
        };
        end_if_unused(all, oldest, self.limits.room, now)
    }

    /// Ends all contexts that nobody has used for a long time.
    pub fn end_old(&self) {
        let now = self.clock.now();
        if let Some(all) = lock(&self.all).as_mut() {
            let ids: Vec<_> = all.keys().copied().collect();
            for id in ids {
                end_if_unused(all, id, self.limits.age, now);
            }
        }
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
        let now = self.clock.now();
        let mut calls = lock(&context.calls);
        calls.use_at(now);
        if let Some(known) = calls.find(order.request, content)? {
            return Ok(known);
        }
        calls.has_room(now)?;
        // Last, as a call that is known, or that cannot begin, needs none.
        let size = u32::try_from(order.size).unwrap_or(u32::MAX);
        let room = self.requests.clone().try_acquire_many_owned(size);
        let room =
            room.map_err(|_| busy("the service is busy with other large calls. Try again later"))?;
        let job = order
            .tool
            .job
            .then(|| self.jobs.clone().try_acquire_owned());
        let job = job
            .transpose()
            .map_err(|_| busy("the service is busy with other programs. Try again later"))?;
        let stop = Arc::new(Stop::new().map_err(internal)?);
        let later = calls.begin(order.request, content, stop.clone());
        let (context, clock) = (context.clone(), self.clock.clone());
        let spawner = self.spawner.clone();
        spawn_blocking(move || {
            let reply = context.work(order, &stop, spawner.upgrade().as_deref());
            // Before the client hears of it, and sends the next call.
            drop((room, job));
            lock(&context.calls).end(reply, clock.now());
        });
        Ok(Known::Running(later))
    }

    /// Stops a call, and waits for its end.
    pub async fn stop(&self, context: Id, request: Id) -> Result<(), Error> {
        let later = {
            let context = self.find(context)?;
            let (mut calls, now) = (lock(&context.calls), self.clock.now());
            calls.use_at(now);
            calls.stop(request, now)?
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

/// Returns whether it was ended. Its files are deleted a moment later.
fn end_if_unused(
    all: &mut HashMap<Id, Arc<Context>>,
    id: Id,
    time: Duration,
    now: Instant,
) -> bool {
    // By the same lock a call begins. So either it runs, and the context stays, or
    // it does not begin any more.
    let is_over = all
        .get(&id)
        .is_some_and(|context| lock(&context.calls).close_if_unused(time, now));
    if is_over && let Some(context) = all.remove(&id) {
        log(format_args!(
            "a context ended: not used for {} minutes",
            time.as_secs() / 60
        ));
        drop(context.end());
    }
    is_over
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
    fn work(&self, order: Order, stop: &Stop, spawner: Option<&Spawner>) -> Reply {
        let start = Instant::now();
        let result = match lock(&self.state).as_mut() {
            // The context ended before this began.
            None => Err(stopped()),
            Some(State { folder, put }) => {
                *put = put.map(|calls| calls.saturating_add(1));
                let call = || {
                    let arguments = Arguments::new(order.tool.arguments, &order.arguments)?;
                    let mut work = Work {
                        arguments,
                        folder,
                        put,
                        spawner,
                        stop,
                    };
                    (order.tool.call)(&mut work)
                };
                let result = catch_unwind(AssertUnwindSafe(call));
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
        if reply.body.len() > ANSWER {
            return Err(internal(())).into();
        }
        reply
    }

    /// Stops what runs, and deletes the files as soon as that has ended.
    fn end(self: Arc<Self>) -> JoinHandle<()> {
        lock(&self.calls).close();
        spawn_blocking(move || {
            // Waits for the call.
            drop(lock(&self.state).take());
        })
    }
}

#[cfg(test)]
mod tests {
    use std::fs::Permissions;
    use std::os::unix::fs::PermissionsExt;

    use super::*;
    use crate::tools::table::Answer;

    const TOOL: Tool = Tool {
        name: "trial",
        description: "For a test",
        arguments: &[],
        runs: true,
        job: false,
        needs: &[],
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

    /// A call and a ninth context that come at the same moment: both orders.
    #[test]
    fn a_context_that_makes_room_takes_no_call() {
        let parent = tempfile::tempdir().expect("a folder");
        let mode = Permissions::from_mode(0o700);
        std::fs::set_permissions(parent.path(), mode).expect("changed");
        let home = Arc::new(Home::new(parent.path()).expect("a folder"));
        let clock = Clock::default();
        let limits = Limits {
            contexts: 1,
            ..Limits::default()
        };
        let contexts = Contexts::new(home, Weak::new(), limits, clock.clone());
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        let runtime = runtime.expect("a runtime");
        let _inside = runtime.enter();
        contexts.make(1).expect("made");
        let code = |result: Result<(), Error>| result.map_err(|error| error.code);
        clock.move_on(limits.room);

        // The call is first. It uses the context, whether it still runs or not.
        let context = contexts.find(1).expect("there");
        let known = contexts.begin_in(&context, order(1)).expect("begun");
        assert_eq!(code(contexts.make(2)), Err("busy"));
        runtime.block_on(wait(known)).expect("an answer");
        assert_eq!(code(contexts.make(2)), Err("busy"));

        // The other one is first, after the call has found its context.
        clock.move_on(limits.room);
        let folder = lock(&context.state);
        assert_eq!(code(contexts.make(2)), Ok(()));
        let late = contexts.begin_in(&context, order(3));
        assert_eq!(
            late.map_err(|error| error.code).err(),
            Some("no_such_context")
        );
        assert!(folder.is_some());
    }

    #[test]
    fn a_context_that_ends_after_it_was_found_takes_no_call() {
        let parent = tempfile::tempdir().expect("a folder");
        let mode = Permissions::from_mode(0o700);
        std::fs::set_permissions(parent.path(), mode).expect("changed");
        let home = Arc::new(Home::new(parent.path()).expect("a folder"));
        let contexts = Contexts::new(home, Weak::new(), Limits::default(), Clock::default());
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        let runtime = runtime.expect("a runtime");
        let _inside = runtime.enter();
        contexts.make(1).expect("made");
        let context = contexts.find(1).expect("there");
        let before = contexts.begin_in(&context, order(1)).expect("begun");
        runtime.block_on(wait(before)).expect("an answer");

        // As long as this is locked, the end cannot delete the files. So nothing
        // but what is tried here keeps a call from beginning.
        let folder = lock(&context.state);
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
        assert!(lock(&context.state).is_none());
    }
}
