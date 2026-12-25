//! Accepts connections and routes each request.

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use http::header::{CONNECTION, CONTENT_TYPE, HOST};
use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode, Version};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::archive::archive_assets;
use crate::body::{Body, BoxError, empty, full};
use crate::config::Settings;
use crate::headers::{joined, overlay, wants_upgrade};
use crate::host::host_allowed;
use crate::log::error_code;
use crate::policy::{PolicyKind, REPORTING_ENDPOINTS, SCREEN_RUNTIME_PATH, policy_for};
use crate::screen::{self, Authority, Rewriter};
use crate::site::{Site, path_of};
use crate::theme::ThemeFiles;
use crate::upstream::{self, Connector, HttpClient, KEEPALIVE};
use crate::{proxy, stack_probe};

/// Node's `headersTimeout`; it also ends a connection that sits idle.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(60);
/// The largest request head, and the most one connection reads ahead.
const MAX_HEAD_BYTES: usize = 64 * 1024;

pub struct App {
    pub settings: Settings,
    pub api: HttpClient,
    pub screens: HttpClient,
    pub connector: Connector,
    pub authority: Authority,
    pub rewriter: Rewriter,
    pub tasks: TaskTracker,
    site: Site,
    theme: Option<Arc<ThemeFiles>>,
}

impl App {
    pub fn new(
        root: PathBuf,
        settings: Settings,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Arc<Self>, BoxError> {
        let root = root.canonicalize()?;
        let dist = root.join("dist");
        let archive = std::fs::read_to_string(dist.join("build-id")).and_then(|build| {
            archive_assets(
                &dist.join("assets"),
                &root.join("asset-archive"),
                build.trim(),
                SystemTime::now(),
            )
        });
        let archive = archive.unwrap_or_else(|error| {
            let code = error_code(&error);
            settings
                .log
                .warn("web.asset_archive_failed", &[("error.code", code.into())]);
            None
        });
        let connector = upstream::connector(env, &settings.log)?;
        let api = upstream::client(connector.clone());
        let theme = settings
            .theme_file
            .clone()
            .map(|file| Arc::new(ThemeFiles::new(file, settings.log.clone())));
        Ok(Arc::new(Self {
            site: Site::new(dist, archive, &settings)?,
            authority: Authority::new(&settings, api.clone())?,
            // A pool of its own: the computers are untrusted.
            screens: upstream::client(connector.clone()),
            rewriter: Rewriter::new()?,
            tasks: TaskTracker::new(),
            api,
            connector,
            theme,
            settings,
        }))
    }
}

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

/// The headers every response starts with; a proxied response's own replace them.
fn base_headers(app: &App, url: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    let pathname = path_of(url);
    if pathname != SCREEN_RUNTIME_PATH {
        headers.insert("x-frame-options", HeaderValue::from_static("SAMEORIGIN"));
    }
    let policies = &app.settings.policies;
    if let Some(kind) = policy_for(pathname) {
        let policy = match kind {
            PolicyKind::App => &policies.app,
            PolicyKind::Viewer => &policies.viewer,
            PolicyKind::Screen => &policies.screen,
            PolicyKind::Runtime => &policies.runtime,
        };
        headers.insert("content-security-policy", policy.clone());
        headers.insert(
            "reporting-endpoints",
            HeaderValue::from_static(REPORTING_ENDPOINTS),
        );
    }
    // A shared page's link is its only key: keep it out of search results and Referer.
    if url.starts_with("/p/") || pathname == "/review" || url.starts_with("/review/") {
        headers.insert(
            "x-robots-tag",
            HeaderValue::from_static("noindex, nofollow"),
        );
        headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    }
    headers
}

async fn upgrade(
    app: &Arc<App>,
    peer: &Peer,
    url: &str,
    request: Request<Incoming>,
) -> Result<Response<Body>, Aborted> {
    if proxy::forwards_socket(url) {
        return proxy::forward_socket(app, peer, url, request).await;
    }
    let path = screen::request_path(url).ok_or(Aborted)?;
    screen::upgrade(app, peer, path, request).await
}

async fn handle(
    app: &Arc<App>,
    peer: &Peer,
    request: Request<Incoming>,
) -> Result<Response<Body>, Aborted> {
    let url = request.uri().to_string();
    let method = request.method().clone();
    if method == Method::CONNECT {
        return Err(Aborted);
    }
    let host = joined(request.headers(), HOST);
    if host.is_none() && request.version() == Version::HTTP_11 {
        let mut response = Response::new(empty());
        *response.status_mut() = StatusCode::BAD_REQUEST;
        response
            .headers_mut()
            .insert(CONNECTION, HeaderValue::from_static("close"));
        return Ok(response);
    }
    let allowed = host_allowed(host.as_deref(), &app.settings.allowed_hosts);
    if wants_upgrade(request.headers()) {
        if allowed {
            return upgrade(app, peer, &url, request).await;
        }
        let mut response = Response::new(empty());
        *response.status_mut() = StatusCode::NOT_FOUND;
        response
            .headers_mut()
            .insert(CONNECTION, HeaderValue::from_static("close"));
        return Ok(response);
    }
    if !allowed {
        let mut response = Response::new(full("Blocked request. This host is not allowed."));
        *response.status_mut() = StatusCode::FORBIDDEN;
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("text/plain"));
        return Ok(response);
    }

    let mut base = base_headers(app, &url);
    let pathname = path_of(&url);
    let own = match app.site.missing_asset(&method, pathname).await {
        Ok(Some(response)) => Ok(Some(response)),
        Ok(None) => Ok(match &app.theme {
            Some(theme) => theme.respond(pathname).await,
            None => None,
        }),
        Err(error) => Err(error),
    };
    let own = match own {
        Ok(None) if pathname == stack_probe::PATH => Ok(Some(stack_probe::respond(
            &app.settings,
            request.headers(),
            peer.local,
        ))),
        own => own,
    };
    let answered = match own {
        Ok(Some(response)) => Ok(response),
        Ok(None) => {
            if let Some(delay) = app.settings.asset_delay
                && !["/api", "/rpc", "/novnc"]
                    .iter()
                    .any(|prefix| pathname.starts_with(prefix))
            {
                tokio::time::sleep(delay).await;
            }
            if let Some(path) = screen::request_path(&url) {
                return Ok(screen::serve(app, peer, path, request, base).await);
            }
            if proxy::forwards_to_api(&url) {
                return Ok(proxy::forward(app, peer, &url, request, base).await);
            }
            app.site.respond(&method, &url, request.headers()).await
        }
        Err(error) => Err(error),
    };
    let mut response = answered.unwrap_or_else(|_| {
        let mut failed = Response::new(empty());
        *failed.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
        failed
    });
    overlay(&mut base, std::mem::take(response.headers_mut()));
    *response.headers_mut() = base;
    Ok(response)
}

async fn connection(app: Arc<App>, stream: TcpStream, stop: CancellationToken) {
    let (Ok(remote), Ok(local)) = (stream.peer_addr(), stream.local_addr()) else {
        return;
    };
    let _ = stream.set_nodelay(true);
    let keepalive = socket2::TcpKeepalive::new().with_time(KEEPALIVE);
    let _ = socket2::SockRef::from(&stream).set_tcp_keepalive(&keepalive);
    let kill = stop.child_token();
    let peer = Arc::new(Peer {
        remote: remote.ip(),
        local: local.ip(),
        kill: kill.clone(),
    });
    let service = service_fn(move |request| {
        let (app, peer) = (app.clone(), peer.clone());
        async move { handle(&app, &peer, request).await }
    });
    let serving = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT)
        .max_buf_size(MAX_HEAD_BYTES)
        .serve_connection(TokioIo::new(stream), service)
        .with_upgrades();
    tokio::select! {
        // An error here is a client that went away or an answer that was refused on purpose.
        _ = serving => {}
        () = kill.cancelled() => {}
    }
}

/// Serves until `stop`, then closes every connection.
pub async fn serve(listener: TcpListener, app: Arc<App>, stop: CancellationToken) {
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = stop.cancelled() => break,
        };
        match accepted {
            Ok((stream, _)) => {
                app.tasks
                    .spawn(connection(app.clone(), stream, stop.clone()));
            }
            // Out of file descriptors, most likely; wait for some to close instead of spinning.
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
    drop(listener);
    app.tasks.close();
    app.tasks.wait().await;
}
