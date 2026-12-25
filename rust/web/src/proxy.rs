//! Forwards the API's routes. Mirrors `apps/web/server/api-proxy.ts` and the forwarding half of
//! `standalone-server.ts`.

use std::sync::atomic::Ordering;
use std::time::Duration;

use http::header::{CONNECTION, CONTENT_TYPE, HOST};
use http::{HeaderMap, HeaderValue, Request, Response, StatusCode, Uri};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper::upgrade::Upgraded;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use crate::headers::{forwarded_for, overlay, without_hop_by_hop};
use crate::server::{Aborted, App, Peer};
use crate::site::path_of;
use rakazo_core::body::{Body, Deadline, empty};

/// Node's `requestTimeout`: how long a client may take to send one whole request.
const REQUEST_BODY_LIMIT: Duration = Duration::from_secs(300);
/// How long the other direction of a tunnel may outlive the first one to end.
const HALF_CLOSED_GRACE: Duration = Duration::from_secs(30);

/// Prefixes of the request's path and query the API takes.
const API_PREFIXES: [&str; 6] = [
    "/api",
    "/rpc",
    "/.well-known/apple-app-site-association",
    "/.well-known/assetlinks.json",
    "/.well-known/oauth-authorization-server",
    "/.well-known/oauth-protected-resource",
];
/// The only paths an upgrade is forwarded for, matched exactly.
const API_SOCKETS: [&str; 4] = [
    "/api/devices/connect",
    "/api/devices/browser-egress",
    "/api/devices/browser-egress/join",
    "/api/voice/live",
];

pub fn forwards_to_api(url: &str) -> bool {
    API_PREFIXES.iter().any(|prefix| url.starts_with(prefix))
}

pub fn forwards_socket(url: &str) -> bool {
    API_SOCKETS.contains(&path_of(url))
}

fn api_request(
    app: &App,
    peer: &Peer,
    url: &str,
    method: http::Method,
    headers: &HeaderMap,
    body: Body,
) -> Option<Request<Body>> {
    let target = &app.settings.api;
    let uri = Uri::builder()
        .scheme(target.scheme.clone())
        .authority(target.authority.clone())
        .path_and_query(url)
        .build()
        .ok()?;
    let mut request = Request::new(body);
    *request.method_mut() = method;
    *request.uri_mut() = uri;
    let mut forwarded = without_hop_by_hop(headers);
    forwarded.insert("x-forwarded-for", forwarded_for(headers, peer.remote)?);
    forwarded.insert(HOST, HeaderValue::from_str(target.authority.as_str()).ok()?);
    *request.headers_mut() = forwarded;
    Some(request)
}

pub async fn forward(
    app: &App,
    peer: &Peer,
    url: &str,
    request: Request<Incoming>,
    base: HeaderMap,
) -> Response<Body> {
    let (head, body) = request.into_parts();
    let (body, expired) = Deadline::new(body, REQUEST_BODY_LIMIT);
    let sent = match api_request(
        app,
        peer,
        url,
        head.method,
        &head.headers,
        body.boxed_unsync(),
    ) {
        Some(request) => app.api.request(request).await.ok(),
        None => None,
    };
    let mut response = Response::new(empty());
    *response.headers_mut() = base;
    match sent {
        Some(upstream) => {
            let (head, body) = upstream.into_parts();
            *response.status_mut() = head.status;
            overlay(response.headers_mut(), without_hop_by_hop(&head.headers));
            // An API that drops mid-stream ends this body with an error, which closes the
            // client's connection instead of leaving it waiting.
            *response.body_mut() = body.map_err(Into::into).boxed_unsync();
        }
        None if expired.load(Ordering::Acquire) => {
            *response.status_mut() = StatusCode::REQUEST_TIMEOUT;
        }
        None => {
            *response.status_mut() = StatusCode::BAD_GATEWAY;
            response
                .headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        }
    }
    response
}

pub async fn forward_socket(
    app: &App,
    peer: &Peer,
    url: &str,
    mut request: Request<Incoming>,
) -> Result<Response<Body>, Aborted> {
    let client = hyper::upgrade::on(&mut request);
    let mut forwarded = api_request(
        app,
        peer,
        url,
        request.method().clone(),
        request.headers(),
        empty(),
    )
    .ok_or(Aborted)?;
    forwarded
        .headers_mut()
        .insert(CONNECTION, HeaderValue::from_static("Upgrade"));
    let mut upstream = app.api.request(forwarded).await.map_err(|_| Aborted)?;
    if upstream.status() == StatusCode::SWITCHING_PROTOCOLS {
        let api = hyper::upgrade::on(&mut upstream);
        let kill = peer.kill.clone();
        app.tasks.spawn(async move {
            if let Ok((client, api)) = tokio::try_join!(client, api) {
                relay(client, TokioIo::new(api), &kill).await;
            }
        });
        let (head, _) = upstream.into_parts();
        return Ok(Response::from_parts(head, empty()));
    }
    // A refused upgrade is an ordinary response, and the last one on this connection.
    let (head, body) = upstream.into_parts();
    let mut response = Response::new(body.map_err(Into::into).boxed_unsync());
    *response.status_mut() = head.status;
    *response.headers_mut() = without_hop_by_hop(&head.headers);
    response
        .headers_mut()
        .insert(CONNECTION, HeaderValue::from_static("close"));
    Ok(response)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_typescript_routes() {
        let routes: serde_json::Value =
            serde_json::from_str(include_str!("../generated/routes.json")).unwrap();
        let sorted = |known: &[&str]| {
            let mut known: Vec<String> = known.iter().map(|&route| route.to_owned()).collect();
            known.sort();
            known
        };
        assert_eq!(routes["prefixes"], serde_json::json!(sorted(&API_PREFIXES)));
        assert_eq!(routes["sockets"], serde_json::json!(sorted(&API_SOCKETS)));
    }

    #[test]
    fn forwards_only_the_apis_routes() {
        for url in [
            "/api/x",
            "/rpc/a?b",
            "/.well-known/oauth-protected-resource/api/mcp",
        ] {
            assert!(forwards_to_api(url), "{url}");
        }
        for url in ["/", "/chat/api", "/.well-known/other", "//api"] {
            assert!(!forwards_to_api(url), "{url}");
        }
        assert!(forwards_socket("/api/voice/live?x=1"));
        for url in ["/api/voice/live/", "/api/voice/livelier", "/api/x", "/rpc"] {
            assert!(!forwards_socket(url), "{url}");
        }
    }
}
