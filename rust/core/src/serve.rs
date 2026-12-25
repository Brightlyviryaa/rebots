//! Accepts HTTP connections with the limits Node's server has, and ends each one on request.

use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use http::{Request, Response};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::body::Body;
use crate::upstream::KEEPALIVE;

/// Node's `headersTimeout`; it also ends a connection that sits idle.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(60);
/// The largest request head, and the most one connection reads ahead.
const MAX_HEAD_BYTES: usize = 64 * 1024;

/// One client connection. Cancelling `kill` closes it, and with it everything its requests hold.
pub struct Peer {
    pub remote: IpAddr,
    pub local: IpAddr,
    pub kill: CancellationToken,
}

/// Closes the connection without an answer.
#[derive(Debug)]
pub struct Aborted;

impl std::fmt::Display for Aborted {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("connection closed without an answer")
    }
}

impl std::error::Error for Aborted {}

/// What a stopping server does with the connections it still has.
#[derive(Clone, Copy)]
pub enum OnStop {
    Close,
    /// Closes those that sit idle and lets the others finish the request they are on.
    Drain,
}

async fn connection<A, F>(answer: A, stream: TcpStream, stop: CancellationToken, on_stop: OnStop)
where
    A: Fn(Arc<Peer>, Request<Incoming>) -> F,
    F: Future<Output = Result<Response<Body>, Aborted>>,
{
    let (Ok(remote), Ok(local)) = (stream.peer_addr(), stream.local_addr()) else {
        return;
    };
    let _ = stream.set_nodelay(true);
    let keepalive = socket2::TcpKeepalive::new().with_time(KEEPALIVE);
    let _ = socket2::SockRef::from(&stream).set_tcp_keepalive(&keepalive);
    let kill = match on_stop {
        OnStop::Close => stop.child_token(),
        OnStop::Drain => CancellationToken::new(),
    };
    let peer = Arc::new(Peer {
        remote: remote.ip(),
        local: local.ip(),
        kill: kill.clone(),
    });
    let service = service_fn(move |request| answer(peer.clone(), request));
    let serving = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT)
        .max_buf_size(MAX_HEAD_BYTES)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades();
    tokio::pin!(serving);
    tokio::select! {
        // An error here is a client that went away or an answer that was refused on purpose.
        _ = &mut serving => return,
        () = kill.cancelled() => return,
        () = stop.cancelled(), if matches!(on_stop, OnStop::Drain) => {}
    }
    serving.as_mut().graceful_shutdown();
    let _ = serving.await;
}

/// Serves until `stop`, then ends every connection as `on_stop` says and waits for all of `tasks`.
pub async fn serve<A, F>(
    listener: TcpListener,
    tasks: &TaskTracker,
    stop: CancellationToken,
    on_stop: OnStop,
    answer: A,
) where
    A: Fn(Arc<Peer>, Request<Incoming>) -> F + Clone + Send + 'static,
    F: Future<Output = Result<Response<Body>, Aborted>> + Send + 'static,
{
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = stop.cancelled() => break,
        };
        match accepted {
            Ok((stream, _)) => {
                tasks.spawn(connection(answer.clone(), stream, stop.clone(), on_stop));
            }
            // Out of file descriptors, most likely; wait for some to close instead of spinning.
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    drop(listener);
    tasks.close();
    tasks.wait().await;
}

/// Lets the process open as many files as its hard limit allows, as Node does when it starts.
pub fn raise_file_limit() {
    use rustix::process::{Resource, Rlimit, getrlimit, setrlimit};
    let limit = getrlimit(Resource::Nofile);
    // Without it the service still works, with room for fewer connections.
    let _ = setrlimit(
        Resource::Nofile,
        Rlimit {
            current: limit.maximum,
            maximum: limit.maximum,
        },
    );
}
