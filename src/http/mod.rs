//! The common interface for tool servers, over HTTP/1.1.
//!
//! Each connection is for one request. So none is idle, and no client sends a
//! request on one that the service is just closing.

mod access;
mod request;

use std::convert::Infallible;
use std::future::poll_fn;
use std::io;
use std::net::TcpListener;
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;
use std::time::Duration;

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::{CONTENT_TYPE, HeaderValue};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::json;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore, SemaphorePermit};
use tokio::time::{sleep, timeout};

pub use self::access::Secret;
use self::access::{Access, Refused};
pub use self::request::LARGEST;
use crate::calls::{self, Id, Reply};
use crate::contexts::{self, Contexts, Order};
use crate::errors::Error;
use crate::log::log;
use crate::problems::Problems;
use crate::tools::table::{self, Tool, Toolbox};

/// Connections at once. Further ones wait.
const CONNECTIONS: u32 = 200;

/// Requests at once that can be large, as they are in memory while they are read.
const BODIES: usize = 4;

/// Calls at once that are read, run, or are being answered. So this is how many
/// answers can be on their way to clients that do not take them.
const CALLS: usize = 16;

/// The most bytes of the first line and the headers.
const HEAD: usize = 16_384;

/// At the end, when all calls are over, their answers have this long.
const LAST: Duration = Duration::from_secs(1);

/// How long the service waits for a client.
#[derive(Clone, Copy, Debug)]
pub struct Patience {
    /// For the headers.
    pub head: Duration,
    /// For all that comes after them.
    pub body: Duration,
    /// For a connection, whatever it is doing. Otherwise a client that does not
    /// take its answer would keep it for ever.
    pub connection: Duration,
    /// Between two lines in the log about requests that were refused.
    pub refused: Duration,
    /// Between two looks for contexts that nobody uses any more.
    pub old: Duration,
    /// Between two looks for problems of the machine.
    pub problems: Duration,
}

impl Default for Patience {
    fn default() -> Patience {
        Patience {
            head: Duration::from_secs(5),
            body: Duration::from_secs(60),
            // The longest call that the common interface allows, and time to send
            // and to receive.
            connection: Duration::from_secs(720),
            refused: Duration::from_secs(60),
            old: Duration::from_secs(60),
            problems: Duration::from_secs(300),
        }
    }
}

/// Answers requests until `stop`.
pub async fn serve(
    listener: TcpListener,
    secret: &Secret,
    toolboxes: &'static [Toolbox],
    contexts: Contexts,
    problems: Problems,
    patience: Patience,
    stop: impl Future<Output = ()>,
) -> io::Result<()> {
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let server = Arc::new(Server {
        access: Access::new(secret, port),
        toolboxes,
        contexts,
        problems: Arc::new(problems),
        patience,
        connections: Arc::new(Semaphore::new(CONNECTIONS as usize)),
        bodies: Semaphore::new(BODIES),
        calls: Arc::new(Semaphore::new(CALLS)),
        strangers: Strangers::default(),
    });
    {
        let mut accepting = pin!(accept(listener, &server));
        let mut reporting = pin!(server.strangers.report(patience.refused));
        let mut tidying = pin!(server.tidy());
        let mut looking = pin!(server.look());
        let mut stop = pin!(stop);
        poll_fn(|context| {
            if stop.as_mut().poll(context).is_ready() {
                return Poll::Ready(());
            }
            // These never end.
            let _ = accepting.as_mut().poll(context);
            let _ = reporting.as_mut().poll(context);
            let _ = tidying.as_mut().poll(context);
            let _ = looking.as_mut().poll(context);
            Poll::Pending
        })
        .await;
    }
    server.contexts.end_all().await;
    let _ = timeout(LAST, server.connections.acquire_many(CONNECTIONS)).await;
    server.strangers.log();
    Ok(())
}

async fn accept(listener: tokio::net::TcpListener, server: &Arc<Server>) -> Infallible {
    loop {
        let place = server.connections.clone().acquire_owned().await;
        let place = place.expect("nobody closes it");
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(connection(stream, server.clone(), place));
            }
            // The client is gone, or there are too many open files.
            Err(_) => sleep(Duration::from_millis(100)).await,
        }
    }
}

async fn connection(
    stream: tokio::net::TcpStream,
    server: Arc<Server>,
    _place: OwnedSemaphorePermit,
) {
    // The place of a call is given back with the connection, when all of the
    // answer is sent or the client is gone.
    let place = Mutex::new(None);
    let service = service_fn(|request| {
        let (server, place) = (server.clone(), &place);
        async move { Ok::<_, Infallible>(server.answer(request, place).await) }
    });
    let connection = hyper::server::conn::http1::Builder::new()
        .keep_alive(false)
        .max_buf_size(HEAD)
        .timer(TokioTimer::new())
        .header_read_timeout(server.patience.head)
        .serve_connection(TokioIo::new(stream), service);
    // An error is one of the client, or of the way to it.
    let _ = timeout(server.patience.connection, connection).await;
}

struct Server {
    access: Access,
    toolboxes: &'static [Toolbox],
    contexts: Contexts,
    problems: Arc<Problems>,
    patience: Patience,
    connections: Arc<Semaphore>,
    bodies: Semaphore,
    calls: Arc<Semaphore>,
    strangers: Strangers,
}

/// What a connection with a call keeps until it ends.
type Place = Mutex<Option<OwnedSemaphorePermit>>;

impl Server {
    /// Ends contexts that nobody uses any more.
    async fn tidy(&self) -> Infallible {
        loop {
            sleep(self.patience.old).await;
            self.contexts.end_old();
        }
    }

    /// Looks for problems of the machine, as they can come and go.
    async fn look(&self) -> Infallible {
        loop {
            sleep(self.patience.problems).await;
            let problems = self.problems.clone();
            let _ = tokio::task::spawn_blocking(move || problems.look_again()).await;
        }
    }

    async fn answer(&self, request: Request<Incoming>, place: &Place) -> Response<Full<Bytes>> {
        let result = match self.access.check(request.uri(), request.headers()) {
            Ok(()) => self.find(request, place).await,
            Err(refused) => {
                self.strangers.count(refused);
                Err(refused.into())
            }
        };
        let reply = result.unwrap_or_else(|error| Err(error).into());
        let mut response = Response::new(Full::new(reply.body));
        *response.status_mut() =
            StatusCode::from_u16(reply.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let json = HeaderValue::from_static("application/json");
        response.headers_mut().insert(CONTENT_TYPE, json);
        response
    }

    async fn find(&self, request: Request<Incoming>, place: &Place) -> Result<Reply, Error> {
        let (head, body) = request.into_parts();
        // With what follows a `?`, as nothing here has that.
        let path = head.uri.path_and_query().map_or("", |path| path.as_str());
        let parts: Vec<_> = path.split('/').collect();
        let method = &head.method;
        let wrong = |wanted| {
            let message = format!("this is only for {wanted}");
            Err(Error::new(405, "wrong_method", message))
        };
        match parts[..] {
            ["", "v1", "info"] if method == Method::GET => {
                Ok(Ok(table::info(self.toolboxes, &self.problems.last())).into())
            }
            ["", "v1", "info"] => wrong("GET"),
            ["", "v1", "tools", name] if !name.is_empty() => {
                if method != Method::POST {
                    return wrong("POST");
                }
                let tool = table::find(self.toolboxes, name);
                self.call(tool, body, place).await
            }
            ["", "v1", "contexts", context] => {
                if method != Method::PUT && method != Method::DELETE {
                    return wrong("PUT and DELETE");
                }
                let () = self.read_small(body, request::empty).await?;
                let context = context_by(context)?;
                if method == Method::PUT {
                    self.contexts.make(context)?;
                } else {
                    self.contexts.end(context).await?;
                }
                Ok(Ok(json!({})).into())
            }
            ["", "v1", "contexts", context, "stop"] => {
                if method != Method::POST {
                    return wrong("POST");
                }
                let request = self.read_small(body, request::stop).await?;
                self.contexts.stop(context_by(context)?, request).await?;
                Ok(Ok(json!({})).into())
            }
            _ => Err(Error::new(404, "not_found", "there is nothing here")),
        }
    }

    /// Reads the body of a request without arguments. It waits for no large one, as
    /// a stop has to come through at once.
    async fn read_small<T>(
        &self,
        body: Incoming,
        understand: fn(&[u8]) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let whole = timeout(self.patience.body, request::read(body, request::SMALL)).await;
        understand(&whole.map_err(late)??)
    }

    /// Reads the body of a call, and looks through it on another thread, as it can be large.
    /// Until the guard is dropped, this counts as one of the large ones.
    async fn read<T: Send + 'static>(
        &self,
        body: Incoming,
        understand: fn(&[u8]) -> Result<T, Error>,
    ) -> Result<(T, usize, SemaphorePermit<'_>), Error> {
        let whole = async {
            let place = self.bodies.acquire().await;
            let place = place.expect("nobody closes it");
            Ok::<_, Error>((request::read(body, LARGEST).await?, place))
        };
        let whole = timeout(self.patience.body, whole).await;
        let (body, place) = whole.map_err(late)??;
        let size = body.len();
        let understood = tokio::task::spawn_blocking(move || understand(&body)).await;
        let broken = |_| Error::new(500, "internal", "the service made a mistake");
        Ok((understood.map_err(broken)??, size, place))
    }

    /// `tool` is `None` if there is no such tool. The client hears that only after
    /// its request was read, or it might not get the answer.
    async fn call(
        &self,
        tool: Option<&'static Tool>,
        body: Incoming,
        place: &Place,
    ) -> Result<Reply, Error> {
        let reply = self.reply(tool, body, place).await;
        // A call that was carried out has its line already.
        if let Err(error) = &reply {
            // A name that is not known could be anything.
            let name = tool.map_or("?", |tool| tool.name);
            log(format_args!("{name}: {}", error.code));
        }
        reply
    }

    async fn reply(
        &self,
        tool: Option<&'static Tool>,
        body: Incoming,
        kept: &Place,
    ) -> Result<Reply, Error> {
        // Before anything is done. If the call was carried out before, its answer
        // is still there for the next try.
        let own = timeout(self.patience.body, self.calls.clone().acquire_owned()).await;
        let own = own.ok().and_then(Result::ok).ok_or_else(|| {
            let message = "too many clients do not take their answers. Try again later";
            Error::new(429, "busy", message)
        })?;
        *kept.lock().unwrap_or_else(PoisonError::into_inner) = Some(own);

        let (call, size, place) = self.read(body, request::call).await?;
        let tool =
            tool.ok_or_else(|| Error::new(404, "no_such_tool", "there is no tool of this name"))?;
        let known = self.contexts.begin(Order {
            context: call.context,
            request: call.request,
            tool,
            arguments: call.arguments,
            size,
        });
        // From now on, the arguments are gone or count for the calls that run.
        drop(place);
        contexts::wait(known?).await
    }
}

fn late<T>(_: T) -> Error {
    Error::new(408, "timeout", "the request did not arrive in time")
}

fn context_by(name: &str) -> Result<Id, Error> {
    let message = "the name of a context has to be 32 hexadecimal digits";
    calls::id(name).ok_or_else(|| Error::invalid(message))
}

/// Requests that were refused. Nobody is locked out for them: all programs of a
/// machine have the same address, so any of them could lock out the user.
#[derive(Default)]
struct Strangers {
    secret: AtomicU64,
    page: AtomicU64,
    news: Notify,
}

impl Strangers {
    fn count(&self, refused: Refused) {
        let counter = match refused {
            Refused::Secret => &self.secret,
            Refused::Page => &self.page,
        };
        counter.fetch_add(1, Ordering::Relaxed);
        self.news.notify_one();
    }

    /// Logs them, but not each: otherwise a stranger could fill the log.
    async fn report(&self, pause: Duration) -> Infallible {
        loop {
            self.news.notified().await;
            self.log();
            sleep(pause).await;
        }
    }

    fn log(&self) {
        let secret = self.secret.swap(0, Ordering::Relaxed);
        let page = self.page.swap(0, Ordering::Relaxed);
        if secret + page > 0 {
            log(format_args!(
                "refused: {secret} with a wrong secret, {page} from web pages or for another host"
            ));
        }
    }
}
