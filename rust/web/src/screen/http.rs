//! Screen pages and their files.

use std::sync::Arc;
use std::time::Duration;

use http::header::{self, HeaderMap, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use tokio::time::Instant;

use super::page;
use super::watch::watch;
use super::{Refusal, bindings, probe_path, with};
use crate::server::{App, Peer};
use rakazo_core::body::{Body, Guarded, empty, full, read_limited};
use rakazo_core::headers::overlay;
use rakazo_core::logging::{Bindings, error_code};

/// How long a silent computer may keep a frame blank. A slow body after its headers keeps flowing.
const HEADERS_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_RETRIES: u32 = 3;

fn answer(base: HeaderMap, status: StatusCode, body: Body) -> Response<Body> {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    *response.headers_mut() = base;
    response
}

pub(super) fn log_refusal(
    app: &App,
    bindings: &Bindings,
    transport: &'static str,
    refusal: Refusal,
) {
    app.settings.log.warn(
        "screen.proxy.target_rejected",
        &with(
            bindings,
            [
                ("screen.transport", transport.into()),
                ("reason", refusal.reason().into()),
            ],
        ),
    );
}

fn unavailable(
    app: &App,
    bindings: &Bindings,
    base: HeaderMap,
    reason: &'static str,
    code: Option<&'static str>,
) -> Response<Body> {
    let code = code.map(|code| ("error.code", code.into()));
    app.settings.log.warn(
        "screen.proxy.http_failed",
        &with(
            bindings,
            [("reason", reason.into())].into_iter().chain(code),
        ),
    );
    answer(
        base,
        StatusCode::BAD_GATEWAY,
        full(format!("Screen unavailable ({reason})")),
    )
}

pub async fn serve(
    app: &Arc<App>,
    peer: &Peer,
    path: String,
    request: Request<Incoming>,
    base: HeaderMap,
) -> Response<Body> {
    let bindings = bindings(&path);
    let confirmed_at = Instant::now();
    // A status-only probe is answered here, after the same access check, and never forwarded.
    let probe = probe_path(&path);
    let resolved = app
        .authority
        .resolve(probe.as_deref().unwrap_or(&path))
        .await;
    if let Err(refusal) = resolved {
        log_refusal(app, &bindings, "http", refusal);
    }
    if probe.is_some() {
        let status = match resolved {
            Ok(target) if target.is_reachable(app).await => StatusCode::NO_CONTENT,
            Ok(_) => StatusCode::BAD_GATEWAY,
            Err(refusal) => refusal.answer().0,
        };
        let mut response = answer(base, status, empty());
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return response;
    }
    let target = match resolved {
        Ok(target) => target,
        Err(refusal) => {
            let (status, body) = refusal.answer();
            return answer(base, status, full(body));
        }
    };

    let mut headers = target.request_headers(request.headers());
    // These describe the browser's connection to this server, not the one to the computer.
    for name in [
        header::CONNECTION,
        header::UPGRADE,
        header::TRANSFER_ENCODING,
    ] {
        headers.remove(name);
    }
    if page::is_novnc_page(&target.path) {
        page::request_whole(&mut headers);
    }
    let method = request.method().clone();
    let retryable = method == Method::GET;
    let mut body = if retryable {
        headers.remove(header::CONTENT_LENGTH);
        None
    } else {
        Some(request.into_body().map_err(Into::into).boxed_unsync())
    };
    let watching = watch(
        app,
        path,
        target.clone(),
        confirmed_at,
        "http",
        bindings.clone(),
        peer.kill.clone(),
    );

    let mut retries = 0;
    let (upstream, tunnel) = loop {
        let mut attempt = Request::new(body.take().unwrap_or_else(empty));
        *attempt.method_mut() = method.clone();
        *attempt.headers_mut() = headers.clone();
        let sent = tokio::time::timeout(HEADERS_TIMEOUT, target.send(app, attempt)).await;
        let more = retryable && retries < MAX_RETRIES;
        match sent {
            Err(_) => return unavailable(app, &bindings, base, "upstream_timeout", None),
            Ok(Ok((response, _))) if response.status().is_server_error() && more => {}
            Ok(Ok(sent)) => break sent,
            Ok(Err(_)) if more => {}
            Ok(Err(error)) => {
                let code = error_code(error.as_ref());
                return unavailable(app, &bindings, base, "upstream_error", Some(code));
            }
        }
        retries += 1;
        tokio::time::sleep(Duration::from_millis(50) * retries).await;
    };

    let (head, body) = upstream.into_parts();
    if head.status.is_client_error() || head.status.is_server_error() {
        app.settings.log.warn(
            "screen.proxy.http_upstream_response",
            &with(
                &bindings,
                [
                    ("http.status", head.status.as_u16().into()),
                    ("screen.retries", retries.into()),
                ],
            ),
        );
    }
    let mut safe = page::sandboxed(&head.headers);
    let mut base = base;
    if page::should_rewrite(&safe, &target.path) {
        let declared = safe
            .get(header::CONTENT_LENGTH)
            .and_then(|length| length.to_str().ok()?.parse::<u64>().ok());
        if declared.is_some_and(|length| length > page::MAX_HTML_BYTES as u64) {
            return unavailable(app, &bindings, base, "html_too_large", None);
        }
        let Ok(html) = read_limited(body, page::MAX_HTML_BYTES).await else {
            return unavailable(app, &bindings, base, "html_read_failed", None);
        };
        let html = app
            .rewriter
            .rewrite(&String::from_utf8_lossy(&html), !target.interactive);
        page::rewritten(&mut safe);
        overlay(&mut base, safe);
        return answer(base, head.status, Guarded::wrap(full(html), watching));
    }
    overlay(&mut base, safe);
    let body = body.map_err(Into::into).boxed_unsync();
    answer(base, head.status, Guarded::wrap(body, (watching, tunnel)))
}
