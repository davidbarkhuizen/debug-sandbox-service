//! What a context knows of its calls, so that none is carried out twice. This
//! does nothing by itself: [`crate::contexts`] does.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hyper::body::Bytes;
use serde_json::Value;
use tokio::sync::watch;

use crate::errors::Error;
use crate::stop::Stop;

/// The name of a context or a call, which a client chooses.
pub type Id = u128;

/// 32 hexadecimal digits.
pub fn id(text: &str) -> Option<Id> {
    let good = text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    good.then(|| Id::from_str_radix(text, 16).ok())?
}

/// An answer as it is sent, for the call and all that repeat it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub body: Bytes,
}

impl From<Result<Value, Error>> for Reply {
    fn from(result: Result<Value, Error>) -> Reply {
        let (status, value) = match result {
            Ok(value) => (200, value),
            Err(error) => (error.status, error.to_json()),
        };
        Reply {
            status,
            body: value.to_string().into(),
        }
    }
}

pub type Later = watch::Receiver<Option<Reply>>;

pub fn stopped() -> Error {
    Error::new(422, "stopped", "the user stopped this call")
}

pub fn gone() -> Error {
    let message = "the state of this service is gone, with all files in it. Nothing was done";
    Error::new(404, "no_such_context", message)
}

/// What is remembered of calls that are over.
#[derive(Clone, Copy, Debug)]
pub struct Memory {
    /// An answer, and that a call was made at all: at least so long.
    pub time: Duration,
    /// That a call was made is remembered longer, if it is not more than this.
    pub calls: usize,
    /// The most bytes of answers, without the last one.
    pub answers: usize,
}

#[derive(Debug)]
enum Call {
    Running {
        content: u64,
        answer: watch::Sender<Option<Reply>>,
        stop: Arc<Stop>,
    },
    Over {
        content: u64,
        at: Instant,
        /// `None` if it is not kept any more.
        answer: Option<Reply>,
    },
    /// It was stopped before it came.
    Stopped { at: Instant },
}

#[derive(Debug)]
pub struct Calls {
    memory: Memory,
    all: HashMap<Id, Call>,
    /// All of them, in the order in which they came.
    order: VecDeque<Id>,
    /// Those whose answer is kept, and how many bytes that are.
    answers: VecDeque<Id>,
    size: usize,
    running: Option<Id>,
    /// When a client last asked for something here, or a call ended.
    used: Instant,
    /// The context has ended, so nothing new begins.
    ended: bool,
}

/// A call that came before.
#[derive(Debug)]
pub enum Known {
    Over(Reply),
    Running(Later),
}

impl Calls {
    pub fn new(memory: Memory, now: Instant) -> Calls {
        Calls {
            memory,
            all: HashMap::new(),
            order: VecDeque::new(),
            answers: VecDeque::new(),
            size: 0,
            running: None,
            used: now,
            ended: false,
        }
    }

    /// A client asks for something.
    pub fn use_at(&mut self, now: Instant) {
        self.used = now;
    }

    /// Since when nobody has used this. `None` while a call runs, as its client
    /// waits for it.
    pub fn unused_since(&self) -> Option<Instant> {
        self.running.is_none().then_some(self.used)
    }

    /// Ends the context if it was not used for so long. Nothing can come between
    /// looking and ending.
    pub fn close_if_unused(&mut self, time: Duration, now: Instant) -> bool {
        let since = self.unused_since();
        let is_old = since.is_some_and(|since| now.duration_since(since) >= time);
        if is_old {
            self.close();
        }
        is_old
    }

    /// Whether this call came before. `content` stands for all that it wants.
    pub fn find(&self, id: Id, content: u64) -> Result<Option<Known>, Error> {
        let Some(call) = self.all.get(&id) else {
            return Ok(None);
        };
        let (Call::Running { content: known, .. } | Call::Over { content: known, .. }) = call
        else {
            return Err(stopped());
        };
        if *known != content {
            return Err(Error::invalid(
                "another call had this request_id, and each call needs a new one",
            ));
        }
        match call {
            Call::Running { answer, .. } => Ok(Some(Known::Running(answer.subscribe()))),
            Call::Over {
                answer: Some(answer),
                ..
            } => Ok(Some(Known::Over(answer.clone()))),
            _ => Err(Error::new(
                422,
                "answer_lost",
                "this call was carried out, but its answer is not kept any more",
            )),
        }
    }

    /// Whether another call can begin now.
    pub fn has_room(&mut self, now: Instant) -> Result<(), Error> {
        if self.ended {
            return Err(gone());
        }
        if self.running.is_some() {
            let message = "another call is running in this context. Wait for its end, or stop it";
            return Err(Error::new(429, "busy", message));
        }
        self.remember(now)
    }

    /// Makes room to remember one more.
    fn remember(&mut self, now: Instant) -> Result<(), Error> {
        while self.all.len() >= self.memory.calls {
            let oldest = self.order.front().copied().unwrap_or_default();
            match self.all.get(&oldest) {
                Some(Call::Over { at, .. } | Call::Stopped { at })
                    if now.duration_since(*at) >= self.memory.time =>
                {
                    self.lose(oldest);
                    self.answers.retain(|id| *id != oldest);
                    self.all.remove(&oldest);
                    self.order.pop_front();
                }
                _ => {
                    let message = "too many calls in a short time. Wait some minutes";
                    return Err(Error::new(429, "busy", message));
                }
            }
        }
        Ok(())
    }

    /// Begins a call, after [`Calls::find`] and [`Calls::has_room`].
    pub fn begin(&mut self, id: Id, content: u64, stop: Arc<Stop>) -> Later {
        let (answer, later) = watch::channel(None);
        let call = Call::Running {
            content,
            answer,
            stop,
        };
        self.all.insert(id, call);
        self.order.push_back(id);
        self.running = Some(id);
        later
    }

    /// The call that runs is over.
    pub fn end(&mut self, reply: Reply, now: Instant) {
        let Some(id) = self.running.take() else {
            return;
        };
        self.used = now;
        let Some(Call::Running {
            content, answer, ..
        }) = self.all.remove(&id)
        else {
            return;
        };
        self.size += reply.body.len();
        let over = Call::Over {
            content,
            at: now,
            answer: Some(reply.clone()),
        };
        self.all.insert(id, over);
        self.answers.push_back(id);
        answer.send_replace(Some(reply));

        // The last answer stays, whatever its size and age.
        while let [oldest, _, ..] = *self.answers.make_contiguous() {
            let is_old = matches!(&self.all.get(&oldest), Some(Call::Over { at, .. })
                if now.duration_since(*at) >= self.memory.time);
            if self.size <= self.memory.answers && !is_old {
                break;
            }
            self.lose(oldest);
            self.answers.pop_front();
        }
    }

    /// Deletes an answer.
    fn lose(&mut self, id: Id) {
        if let Some(Call::Over { answer, .. }) = self.all.get_mut(&id)
            && let Some(reply) = answer.take()
        {
            self.size -= reply.body.len();
        }
    }

    /// Stops a call, also one that did not come yet. Gives its answer if it runs.
    pub fn stop(&mut self, id: Id, now: Instant) -> Result<Option<Later>, Error> {
        match self.all.get(&id) {
            Some(Call::Running { answer, stop, .. }) => {
                stop.ask();
                Ok(Some(answer.subscribe()))
            }
            Some(_) => Ok(None),
            None if self.ended => Err(gone()),
            None => {
                self.remember(now)?;
                self.all.insert(id, Call::Stopped { at: now });
                self.order.push_back(id);
                Ok(None)
            }
        }
    }

    /// The context has ended. Stops the call that runs, and lets no other begin:
    /// nobody could stop that one any more.
    pub fn close(&mut self) {
        self.ended = true;
        if let Some(Call::Running { stop, .. }) = self.running.and_then(|id| self.all.get(&id)) {
            stop.ask();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MEMORY: Memory = Memory {
        time: Duration::from_secs(300),
        calls: 4,
        answers: 100,
    };

    fn reply(size: usize) -> Reply {
        Reply {
            status: 200,
            body: vec![b'x'; size].into(),
        }
    }

    /// One call from beginning to end, if it may begin.
    fn call(calls: &mut Calls, id: Id, size: usize, now: Instant) -> Result<(), &'static str> {
        calls.has_room(now).map_err(|error| error.code)?;
        calls.begin(id, 0, Arc::new(Stop::new().expect("a stop")));
        calls.end(reply(size), now);
        Ok(())
    }

    fn found(calls: &Calls, id: Id) -> &'static str {
        match calls.find(id, 0) {
            Ok(Some(Known::Over(_))) => "answer",
            Ok(Some(Known::Running(_))) => "running",
            Ok(None) => "new",
            Err(error) => error.code,
        }
    }

    #[test]
    fn a_name_has_32_hexadecimal_digits() {
        assert_eq!(id(&format!("{}1f", "0".repeat(30))), Some(31));
        assert_eq!(id(&"F".repeat(32)), Some(Id::MAX));
        for wrong in ["", "1", &"0".repeat(31), &"0".repeat(33), &"g".repeat(32)] {
            assert_eq!(id(wrong), None, "{wrong}");
        }
        assert_eq!(id(&format!("+{}", "0".repeat(31))), None);
    }

    #[test]
    fn answers_go_when_they_are_old_or_too_large_but_never_the_last() {
        let start = Instant::now();
        let mut calls = Calls::new(MEMORY, start);
        assert_eq!(call(&mut calls, 1, 60, start), Ok(()));
        assert_eq!(call(&mut calls, 2, 30, start), Ok(()));
        assert_eq!((found(&calls, 1), found(&calls, 2)), ("answer", "answer"));
        assert_eq!(call(&mut calls, 3, 1_000, start), Ok(()));
        let all = [1, 2, 3].map(|id| found(&calls, id));
        assert_eq!(all, ["answer_lost", "answer_lost", "answer"]);

        let mut calls = Calls::new(MEMORY, start);
        assert_eq!(call(&mut calls, 1, 1, start), Ok(()));
        let later = start + MEMORY.time - Duration::from_secs(1);
        assert_eq!(call(&mut calls, 2, 1, later), Ok(()));
        assert_eq!(found(&calls, 1), "answer");
        assert_eq!(call(&mut calls, 3, 1, start + MEMORY.time), Ok(()));
        assert_eq!(
            (found(&calls, 1), found(&calls, 2)),
            ("answer_lost", "answer")
        );
    }

    #[test]
    fn a_call_is_not_forgotten_too_soon() {
        let start = Instant::now();
        let mut calls = Calls::new(MEMORY, start);
        assert!(calls.stop(1, start).is_ok());
        for id in 2..5 {
            assert_eq!(call(&mut calls, id, 1, start), Ok(()));
        }
        // All that it may remember. It refuses, and does not forget.
        assert_eq!(call(&mut calls, 5, 1, start), Err("busy"));
        assert_eq!(calls.stop(5, start).map_err(|e| e.code).err(), Some("busy"));
        assert_eq!((found(&calls, 1), found(&calls, 2)), ("stopped", "answer"));
        // What it knows already can still be stopped.
        assert!(calls.stop(4, start).is_ok());
        let later = start + MEMORY.time;
        assert_eq!(call(&mut calls, 5, 1, later), Ok(()));
        assert_eq!((found(&calls, 1), found(&calls, 2)), ("new", "answer_lost"));
        assert_eq!(calls.size, 1);
    }

    #[test]
    fn a_context_with_a_call_is_not_unused() {
        let start = Instant::now();
        let hour = Duration::from_secs(3600);
        let mut calls = Calls::new(MEMORY, start);
        assert!(!calls.close_if_unused(hour, start + hour / 2));
        // A call that begins just before the context would have been ended.
        calls.begin(1, 0, Arc::new(Stop::new().expect("a stop")));
        assert!(!calls.close_if_unused(hour, start + 2 * hour));
        assert_eq!(calls.unused_since(), None);
        // The time counts from its end.
        calls.end(reply(1), start + 2 * hour);
        assert!(!calls.close_if_unused(hour, start + 3 * hour - Duration::from_secs(1)));
        calls.use_at(start + 3 * hour);
        assert!(!calls.close_if_unused(hour, start + 4 * hour - Duration::from_secs(1)));
        assert!(calls.close_if_unused(hour, start + 4 * hour));
        // And one just after that.
        assert_eq!(
            call(&mut calls, 2, 1, start + 4 * hour),
            Err("no_such_context")
        );
    }

    #[test]
    fn nothing_begins_after_the_end() {
        let now = Instant::now();
        let mut calls = Calls::new(MEMORY, now);
        assert_eq!(call(&mut calls, 1, 1, now), Ok(()));
        let stop = Arc::new(Stop::new().expect("a stop"));
        calls.begin(2, 0, stop.clone());
        calls.close();
        assert!(stop.is_asked());
        // What it knows has its answer still, and can be stopped.
        assert_eq!((found(&calls, 1), found(&calls, 2)), ("answer", "running"));
        assert!(calls.stop(2, now).is_ok_and(|later| later.is_some()));
        calls.end(reply(1), now);
        assert_eq!(found(&calls, 2), "answer");
        // All else is not even remembered.
        assert_eq!(call(&mut calls, 3, 1, now), Err("no_such_context"));
        assert_eq!(
            calls.stop(3, now).map_err(|e| e.code).err(),
            Some("no_such_context")
        );
        assert_eq!(found(&calls, 3), "new");
    }

    #[test]
    fn only_one_runs() {
        let now = Instant::now();
        let mut calls = Calls::new(MEMORY, now);
        let stop = Arc::new(Stop::new().expect("a stop"));
        let later = calls.begin(1, 0, stop.clone());
        assert_eq!(calls.has_room(now).map_err(|error| error.code), Err("busy"));
        assert_eq!(found(&calls, 1), "running");
        assert_eq!(
            calls.find(1, 7).map_err(|e| e.code).err(),
            Some("invalid_request")
        );
        // Another one is stopped, and this one goes on.
        assert!(calls.stop(2, now).is_ok_and(|later| later.is_none()) && !stop.is_asked());
        assert!(calls.stop(1, now).is_ok_and(|later| later.is_some()) && stop.is_asked());
        assert!(later.borrow().is_none());
        calls.end(reply(1), now);
        assert_eq!(*later.borrow(), Some(reply(1)));
        assert_eq!(
            calls.find(1, 7).map_err(|e| e.code).err(),
            Some("invalid_request")
        );
        assert!(calls.has_room(now).is_ok());
    }
}
