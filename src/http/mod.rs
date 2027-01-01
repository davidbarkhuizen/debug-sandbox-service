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
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::Poll;
use std::time::{Duration, Instant};

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::header::{CONTENT_TYPE, HeaderValue};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde_json::Value;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};
use tokio::time::{sleep, timeout};

pub use self::access::Secret;
use self::access::{Access, Refused};
pub use self::request::LARGEST;
use crate::errors::Error;
use crate::log::log;
use crate::tools::table::{self, Tool, Toolbox};

/// Connections at once. Further ones wait.
const CONNECTIONS: u32 = 200;

/// Requests at once that can be large, as they are in memory while they are read.
const BODIES: usize = 4;

/// The most bytes of the first line and the headers.
const HEAD: usize = 16_384;

/// At the end, requests that are being answered have this long.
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
        }
    }
}

/// Answers requests until `stop`.
pub async fn serve(
    listener: TcpListener,
    secret: &Secret,
    toolboxes: &'static [Toolbox],
    patience: Patience,
    stop: impl Future<Output = ()>,
) -> io::Result<()> {
    let port = listener.local_addr()?.port();
    listener.set_nonblocking(true)?;
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let server = Arc::new(Server {
        access: Access::new(secret, port),
        toolboxes,
        patience,
        connections: Arc::new(Semaphore::new(CONNECTIONS as usize)),
        bodies: Semaphore::new(BODIES),
        strangers: Strangers::default(),
    });
    {
        let mut accepting = pin!(accept(listener, &server));
        let mut reporting = pin!(server.strangers.report(patience.refused));
        let mut stop = pin!(stop);
        poll_fn(|context| {
            if stop.as_mut().poll(context).is_ready() {
                return Poll::Ready(());
            }
            // These two never end.
            let _ = accepting.as_mut().poll(context);
            let _ = reporting.as_mut().poll(context);
            Poll::Pending
        })
        .await;
    }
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
    let service = service_fn(|request| {
        let server = server.clone();
        async move { Ok::<_, Infallible>(server.answer(request).await) }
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
    patience: Patience,
    connections: Arc<Semaphore>,
    bodies: Semaphore,
    strangers: Strangers,
}

impl Server {
    async fn answer(&self, request: Request<Incoming>) -> Response<Full<Bytes>> {
        let result = match self.access.check(request.uri(), request.headers()) {
            Ok(()) => self.find(request).await,
            Err(refused) => {
                self.strangers.count(refused);
                Err(refused.into())
            }
        };
        let (status, value) = match result {
            Ok(value) => (200, value),
            Err(error) => (error.status, error.to_json()),
        };
        let mut response = Response::new(Full::new(Bytes::from(value.to_string())));
        *response.status_mut() =
            StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let json = HeaderValue::from_static("application/json");
        response.headers_mut().insert(CONTENT_TYPE, json);
        response
    }

    async fn find(&self, request: Request<Incoming>) -> Result<Value, Error> {
        // With what follows a `?`, as nothing here has that.
        let path = request
            .uri()
            .path_and_query()
            .map_or("", |path| path.as_str());
        let tool = path.strip_prefix("/v1/tools/");
        let wanted = match tool {
            Some(name) if !name.is_empty() && !name.contains(['/', '?']) => Method::POST,
            None if path == "/v1/info" => Method::GET,
            _ => return Err(Error::new(404, "not_found", "there is nothing here")),
        };
        if *request.method() != wanted {
            let message = format!("this is only for {wanted}");
            return Err(Error::new(405, "wrong_method", message));
        }
        match tool.and_then(|name| table::find(self.toolboxes, name)) {
            None if tool.is_none() => Ok(table::info(self.toolboxes, &[])),
            tool => self.call(tool, request.into_body()).await,
        }
    }

    /// `tool` is `None` if there is no such tool. The client hears that only after
    /// its request was read, or it might not get the answer.
    async fn call(&self, tool: Option<&'static Tool>, body: Incoming) -> Result<Value, Error> {
        let start = Instant::now();
        let result = self.result(tool, body).await;
        // A name that is not known could be anything.
        let name = tool.map_or("?", |tool| tool.name);
        let code = result.as_ref().map_or_else(|error| error.code, |_| "ok");
        let seconds = start.elapsed().as_secs_f32();
        log(format_args!("{name}: {code}, {seconds:.1} s"));
        result
    }

    async fn result(&self, tool: Option<&'static Tool>, body: Incoming) -> Result<Value, Error> {
        let arguments = async {
            let _place = self.bodies.acquire().await;
            request::arguments(&request::read(body).await?)
        };
        let late = |_| Error::new(408, "timeout", "the request did not arrive in time");
        let arguments = timeout(self.patience.body, arguments).await;
        let arguments = arguments.map_err(late)??;
        let tool =
            tool.ok_or_else(|| Error::new(404, "no_such_tool", "there is no tool of this name"))?;
        // On a thread of its own, as it can take long.
        let answer = tokio::task::spawn_blocking(move || (tool.call)(&arguments)).await;
        // It has panicked.
        let broken = |_| Error::new(500, "internal", "the service made a mistake");
        answer.map_err(broken)?.map(|answer| answer.to_json())
    }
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
