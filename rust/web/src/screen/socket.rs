//! The screen's own WebSocket.

use std::sync::Arc;

use http::{Request, Response, StatusCode};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use tokio::time::Instant;

use super::http::log_refusal;
use super::watch::watch;
use super::{bindings, page, with};
use crate::server::{Aborted, App, Peer};
use rakazo_core::body::{Body, Guarded, empty};
use rakazo_core::forward::{Closed, relay};
use rakazo_core::logging::{Bindings, error_code};

/// Logs how a socket ended, on whichever path drops it.
struct Outcome {
    app: Arc<App>,
    bindings: Bindings,
    started: Instant,
    upgraded: bool,
    closed_by: &'static str,
}

impl Outcome {
    fn refused(&self, status: u16) {
        self.app.settings.log.warn(
            "screen.proxy.websocket_handshake_failed",
            &with(
                &self.bindings,
                [
                    ("reason", "upstream_status".into()),
                    ("http.status", status.into()),
                ],
            ),
        );
    }

    fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

impl Drop for Outcome {
    fn drop(&mut self) {
        let details = with(
            &self.bindings,
            [
                ("screen.upgraded", self.upgraded.into()),
                ("screen.duration_ms", self.elapsed_ms().into()),
                ("screen.closed_by", self.closed_by.into()),
            ],
        );
        let log = &self.app.settings.log;
        if !self.upgraded || self.elapsed_ms() < 5_000 {
            log.warn("screen.proxy.websocket_closed", &details);
        } else {
            log.info("screen.proxy.websocket_closed", &details);
        }
    }
}

pub async fn upgrade(
    app: &Arc<App>,
    peer: &Peer,
    path: String,
    mut request: Request<Incoming>,
) -> Result<Response<Body>, Aborted> {
    let bindings = bindings(&path);
    let confirmed_at = Instant::now();
    let target = app.authority.resolve(&path).await.map_err(|refusal| {
        log_refusal(app, &bindings, "websocket", refusal);
        Aborted
    })?;
    let watching = watch(
        app,
        path,
        target.clone(),
        confirmed_at,
        "websocket",
        bindings.clone(),
        peer.kill.clone(),
    );
    let mut outcome = Outcome {
        app: app.clone(),
        bindings,
        started: confirmed_at,
        upgraded: false,
        closed_by: "client",
    };
    let client = hyper::upgrade::on(&mut request);
    let mut handshake = Request::new(empty());
    *handshake.method_mut() = request.method().clone();
    *handshake.headers_mut() = target.request_headers(request.headers());
    for name in [
        http::header::CONTENT_LENGTH,
        http::header::TRANSFER_ENCODING,
    ] {
        handshake.headers_mut().remove(name);
    }
    let (mut upstream, tunnel) = match target.send(app, handshake).await {
        Ok(sent) => sent,
        Err(error) => {
            outcome.closed_by = "upstream";
            let code = error_code(error.as_ref());
            app.settings.log.warn(
                "screen.proxy.websocket_error",
                &with(
                    &outcome.bindings,
                    [
                        ("screen.side", "upstream".into()),
                        ("error.code", code.into()),
                    ],
                ),
            );
            return Err(Aborted);
        }
    };
    if upstream.status() != StatusCode::SWITCHING_PROTOCOLS {
        outcome.refused(upstream.status().as_u16());
        let (mut head, body) = upstream.into_parts();
        page::remove_sensitive(&mut head.headers);
        outcome.closed_by = "upstream";
        head.headers.insert(
            http::header::CONNECTION,
            http::HeaderValue::from_static("close"),
        );
        let body = body.map_err(Into::into).boxed_unsync();
        return Ok(Response::from_parts(
            head,
            Guarded::wrap(body, (watching, tunnel, outcome)),
        ));
    }
    outcome.upgraded = true;
    app.settings.log.info(
        "screen.proxy.websocket_upgraded",
        &with(
            &outcome.bindings,
            [("screen.duration_ms", outcome.elapsed_ms().into())],
        ),
    );
    let screen = hyper::upgrade::on(&mut upstream);
    let (mut head, _) = upstream.into_parts();
    page::remove_sensitive(&mut head.headers);
    let kill = peer.kill.clone();
    app.tasks.spawn(async move {
        // Held until the relay ends: the access checks and the tunnel under the socket. The
        // outcome is moved whole, or the closure would copy the field it logs.
        let _held = (watching, tunnel);
        let mut outcome = outcome;
        let joined = tokio::select! {
            joined = async { tokio::try_join!(client, screen) } => joined,
            () = kill.cancelled() => return,
        };
        if let Ok((client, screen)) = joined {
            outcome.closed_by = match relay(client, TokioIo::new(screen), &kill).await {
                Closed::Client => "client",
                Closed::Upstream => "upstream",
                Closed::Killed => "revoked",
            };
        }
    });
    Ok(Response::from_parts(head, empty()))
}
