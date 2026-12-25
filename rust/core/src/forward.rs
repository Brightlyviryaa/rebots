//! Passes requests and sockets on to another service.

use std::net::IpAddr;
use std::sync::atomic::Ordering;
use std::time::Duration;

use http::header::{CONNECTION, CONTENT_TYPE, HOST};
use http::uri::{Authority, Scheme};
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, Uri};
use http_body_util::BodyExt;
use hyper::body::{Body as HttpBody, Bytes, Incoming};
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use url::Url;

use crate::body::{Body, BoxError, Deadline, boxed, empty};
use crate::headers::without_hop_by_hop;
use crate::serve::Aborted;
use crate::upstream::HttpClient;

/// Node's `requestTimeout`: how long a client may take to send one whole request.
const REQUEST_BODY_LIMIT: Duration = Duration::from_secs(300);
/// How long the other direction of a tunnel may outlive the first one to end.
const HALF_CLOSED_GRACE: Duration = Duration::from_secs(30);

/// Where a service is; only the origin of the address it is given counts.
#[derive(Clone)]
pub struct Target {
    pub scheme: Scheme,
    pub authority: Authority,
}

impl Target {
    /// Reads the address the setting `name` gives.
    pub fn parse(name: &str, value: &str) -> Result<Self, String> {
        let invalid = || format!("{name} must be an http or https URL");
        let url = Url::parse(value).map_err(|_| invalid())?;
        let scheme = match url.scheme() {
            "http" => Scheme::HTTP,
            "https" => Scheme::HTTPS,
            _ => return Err(invalid()),
        };
        let host = url.host_str().ok_or_else(invalid)?;
        let authority = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        Ok(Self {
            scheme,
            authority: authority.parse().map_err(|_| invalid())?,
        })
    }
}

/// How requests reach one service.
#[derive(Clone)]
pub struct Forwarder {
    pub client: HttpClient,
    pub target: Target,
    /// Passes on the caller's `Host` instead of the service's own.
    pub keep_host: bool,
}

/// The header that tells the service who called, and what it says.
pub struct CalledBy {
    pub header: HeaderName,
    pub value: HeaderValue,
}

impl CalledBy {
    pub fn address(header: HeaderName, address: IpAddr) -> Option<Self> {
        let value = HeaderValue::from_str(&address.to_string()).ok()?;
        Some(Self { header, value })
    }
}

/// Why no answer came from the service.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Unanswered {
    /// The client did not send its request in time.
    Late,
    Unreachable,
}

impl Unanswered {
    pub fn respond(self) -> Response<Body> {
        let mut response = Response::new(empty());
        match self {
            Self::Late => *response.status_mut() = StatusCode::REQUEST_TIMEOUT,
            Self::Unreachable => {
                *response.status_mut() = StatusCode::BAD_GATEWAY;
                response
                    .headers_mut()
                    .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
            }
        }
        response
    }
}

impl Forwarder {
    fn request(
        &self,
        url: &str,
        method: Method,
        headers: &HeaderMap,
        called_by: CalledBy,
        body: Body,
    ) -> Option<Request<Body>> {
        let uri = Uri::builder()
            .scheme(self.target.scheme.clone())
            .authority(self.target.authority.clone())
            .path_and_query(url)
            .build()
            .ok()?;
        let mut request = Request::new(body);
        *request.method_mut() = method;
        *request.uri_mut() = uri;
        let mut forwarded = without_hop_by_hop(headers);
        forwarded.insert(called_by.header, called_by.value);
        if !self.keep_host {
            let own = HeaderValue::from_str(self.target.authority.as_str()).ok()?;
            forwarded.insert(HOST, own);
        }
        *request.headers_mut() = forwarded;
        Some(request)
    }

    /// The service's answer, without the headers that describe its connection.
    pub async fn forward<B>(
        &self,
        url: &str,
        request: Request<B>,
        called_by: CalledBy,
    ) -> Result<Response<Body>, Unanswered>
    where
        B: HttpBody<Data = Bytes> + Send + Unpin + 'static,
        B::Error: Into<BoxError>,
    {
        let (head, body) = request.into_parts();
        let (body, expired) = Deadline::new(body, REQUEST_BODY_LIMIT);
        let body = body.boxed_unsync();
        let request = self.request(url, head.method, &head.headers, called_by, body);
        let sent = match request {
            Some(request) => self.client.request(request).await.ok(),
            None => None,
        };
        let Some(upstream) = sent else {
            return Err(if expired.load(Ordering::Acquire) {
                Unanswered::Late
            } else {
                Unanswered::Unreachable
            });
        };
        let (head, body) = upstream.into_parts();
        // A service that drops mid-stream ends this body with an error, which closes the client's
        // connection instead of leaving it waiting.
        let mut response = Response::new(boxed(body));
        *response.status_mut() = head.status;
        *response.headers_mut() = without_hop_by_hop(&head.headers);
        Ok(response)
    }

    /// Joins the client and the service once the service agrees to leave HTTP. `kill` ends both.
    pub async fn forward_socket(
        &self,
        url: &str,
        mut request: Request<Incoming>,
        called_by: CalledBy,
        tasks: &TaskTracker,
        kill: &CancellationToken,
    ) -> Result<Response<Body>, Aborted> {
        let client = hyper::upgrade::on(&mut request);
        let method = request.method().clone();
        let mut forwarded = self
            .request(url, method, request.headers(), called_by, empty())
            .ok_or(Aborted)?;
        forwarded
            .headers_mut()
            .insert(CONNECTION, HeaderValue::from_static("Upgrade"));
        let mut upstream = self.client.request(forwarded).await.map_err(|_| Aborted)?;
        if upstream.status() == StatusCode::SWITCHING_PROTOCOLS {
            let service = hyper::upgrade::on(&mut upstream);
            let kill = kill.clone();
            tasks.spawn(async move {
                if let Ok((client, service)) = tokio::try_join!(client, service) {
                    relay(client, TokioIo::new(service), &kill).await;
                }
            });
            let (head, _) = upstream.into_parts();
            return Ok(Response::from_parts(head, empty()));
        }
        // A refused upgrade is an ordinary response, and the last one on this connection.
        let (head, body) = upstream.into_parts();
        let mut response = Response::new(boxed(body));
        *response.status_mut() = head.status;
        *response.headers_mut() = without_hop_by_hop(&head.headers);
        response
            .headers_mut()
            .insert(CONNECTION, HeaderValue::from_static("close"));
        Ok(response)
    }
}

/// Which side ended a relayed socket.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Closed {
    Client,
    Upstream,
    Killed,
}

/// Carries bytes both ways until a side ends or `kill` fires, holding one fixed buffer each way.
pub async fn relay<U>(client: Upgraded, upstream: U, kill: &CancellationToken) -> Closed
where
    U: AsyncRead + AsyncWrite,
{
    let (mut client_read, mut client_write) = tokio::io::split(TokioIo::new(client));
    let (mut upstream_read, mut upstream_write) = tokio::io::split(upstream);
    let up = async {
        let _ = tokio::io::copy(&mut client_read, &mut upstream_write).await;
        let _ = upstream_write.shutdown().await;
    };
    let down = async {
        let _ = tokio::io::copy(&mut upstream_read, &mut client_write).await;
        let _ = client_write.shutdown().await;
    };
    let carry = async {
        tokio::pin!(up, down);
        tokio::select! {
            () = &mut up => {
                let _ = tokio::time::timeout(HALF_CLOSED_GRACE, down).await;
                Closed::Client
            }
            () = &mut down => {
                let _ = tokio::time::timeout(HALF_CLOSED_GRACE, up).await;
                Closed::Upstream
            }
        }
    };
    tokio::select! {
        closed = carry => closed,
        () = kill.cancelled() => Closed::Killed,
    }
}
