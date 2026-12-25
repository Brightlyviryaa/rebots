//! Forwards the API's routes. Mirrors `apps/web/server/api-proxy.ts` and the forwarding half of
//! `standalone-server.ts`.

use http::{HeaderMap, HeaderName, Request, Response};
use hyper::body::Incoming;
use rakazo_core::body::Body;
use rakazo_core::forward::{CalledBy, Unanswered};
use rakazo_core::headers::{forwarded_for, overlay};

use crate::server::{Aborted, App, Peer};
use crate::site::path_of;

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

/// The caller's chain plus the hop this proxy saw.
fn called_by(headers: &HeaderMap, peer: &Peer) -> Option<CalledBy> {
    Some(CalledBy {
        header: HeaderName::from_static("x-forwarded-for"),
        value: forwarded_for(headers, peer.remote)?,
    })
}

pub async fn forward(
    app: &App,
    peer: &Peer,
    url: &str,
    request: Request<Incoming>,
    mut base: HeaderMap,
) -> Response<Body> {
    let answered = match called_by(request.headers(), peer) {
        Some(called_by) => app.api.forward(url, request, called_by).await,
        None => Err(Unanswered::Unreachable),
    };
    let mut response = answered.unwrap_or_else(Unanswered::respond);
    overlay(&mut base, std::mem::take(response.headers_mut()));
    *response.headers_mut() = base;
    response
}

pub async fn forward_socket(
    app: &App,
    peer: &Peer,
    url: &str,
    request: Request<Incoming>,
) -> Result<Response<Body>, Aborted> {
    let called_by = called_by(request.headers(), peer).ok_or(Aborted)?;
    app.api
        .forward_socket(url, request, called_by, &app.tasks, &peer.kill)
        .await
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
