//! The HTTP interface the API uses. Every path but `/health` needs the updater's own token.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use bytes::Bytes;
use http::{HeaderValue, Method, Request, Response, StatusCode};
use hyper::body::Incoming;
use rakazo_core::answer::{TOO_LARGE, json, read_body, refuse, text};
use rakazo_core::body::Body;
use rakazo_core::failure::Failure;
use rakazo_core::js::parse_json;
use rakazo_core::locks::hold;
use rakazo_core::logging::request::{Answer, logged};
use rakazo_core::secrets::bearer_matches;
use rakazo_core::serve::Aborted;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::images::reference;
use crate::record::Record;
use crate::update::Tags;
use crate::{REFUSED, Updater, request};

/// A request is a repository, a branch and a channel.
const MAX_REQUEST_BYTES: usize = 64 * 1024;

#[derive(Clone, Copy)]
enum Route {
    Health,
    State,
    Plan,
    Apply,
    Rollback,
}

impl Route {
    fn template(self) -> &'static str {
        match self {
            Self::Health => "/health",
            Self::State => "/state",
            Self::Plan => "/plan",
            Self::Apply => "/apply",
            Self::Rollback => "/rollback",
        }
    }

    fn find(method: &Method, path: &str) -> Option<Self> {
        let get = method == Method::GET || method == Method::HEAD;
        let post = method == Method::POST;
        match path {
            "/health" if get => Some(Self::Health),
            "/state" if get => Some(Self::State),
            "/plan" if post => Some(Self::Plan),
            "/apply" if post => Some(Self::Apply),
            "/rollback" if post => Some(Self::Rollback),
            _ => None,
        }
    }
}

/// The request in a body. One that is not JSON asks for nothing, which is then refused.
fn asked(body: &Bytes) -> Result<request::Request, Failure> {
    let text = String::from_utf8_lossy(body);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    request::Request::parse(&parse_json(text).unwrap_or_default())
}

fn is_async(query: &str) -> bool {
    let mut pairs = url::form_urlencoded::parse(query.as_bytes());
    pairs
        .find(|(name, _)| name == "async")
        .is_some_and(|(_, value)| value == "1")
}

impl Updater {
    pub async fn state(&self) -> Result<Value, Failure> {
        let tags = Tags::read(&self.env().await?);
        let checkout = self.checkout().await;
        let settings = &self.settings;
        Ok(json!({
            "deployDir": settings.folder,
            "composeFiles": settings.compose_files,
            "image": settings.image,
            "imageRef": reference(&settings.image, &tags.current)?,
            "running": self.updating.load(Ordering::Acquire),
            "lastRun": hold(&self.last_run).as_ref().map(Record::json),
            "capabilities": { "mainChannel": true, "asyncApply": true },
            "autoUpdateIntervalHours": settings.interval_hours,
            "autoUpdateDisabledReason": settings.schedule_refusal,
            "currentTag": tags.current,
            "previousTag": tags.previous,
            "checkout": checkout.json(),
        }))
    }

    async fn handle(
        self: &Arc<Self>,
        route: Route,
        query: &str,
        body: &Bytes,
    ) -> Result<Response<Body>, Failure> {
        let ok = |body: &Value| json(StatusCode::OK, body);
        Ok(match route {
            Route::Health => ok(&json!({
                "ok": true,
                "service": "updater",
                "image": self.settings.image,
            })),
            Route::State => ok(&self.state().await?),
            Route::Plan => ok(&self.plan(asked(body)?).await?),
            Route::Apply if is_async(query) => {
                self.start(asked(body)?)?;
                json(StatusCode::ACCEPTED, &json!({ "started": true }))
            }
            Route::Apply => ok(&self.apply(asked(body)?).await?.json()),
            Route::Rollback => ok(&self.roll_back().await?.json()),
        })
    }
}

async fn routed(updater: Arc<Updater>, request: Request<Incoming>) -> Answer {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path();
    let answer = |route, response| Answer {
        response,
        route,
        thrown: None,
    };
    let authorization = parts.headers.get(http::header::AUTHORIZATION);
    let authorization = authorization.map(HeaderValue::as_bytes);
    if path != "/health" && !bearer_matches(authorization, &updater.settings.token) {
        return answer(None, refuse(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let Some(route) = Route::find(&parts.method, path) else {
        return answer(None, text(StatusCode::NOT_FOUND, "404 Not Found"));
    };
    let template = Some(route.template());
    let body = match route {
        Route::Plan | Route::Apply => {
            read_body(&parts.headers, body, MAX_REQUEST_BYTES, TOO_LARGE).await
        }
        _ => Ok(Bytes::new()),
    };
    let body = match body {
        Ok(body) => body,
        Err(response) => return answer(template, response),
    };
    let query = parts.uri.query().unwrap_or_default();
    // An update holds a lot while it runs. On the heap, it does not fill the stack of every caller.
    let handled = Box::pin(updater.handle(route, query, &body)).await;
    let response = handled.unwrap_or_else(|failure| {
        let status = if failure.is(REFUSED) {
            StatusCode::BAD_REQUEST
        } else {
            StatusCode::INTERNAL_SERVER_ERROR
        };
        refuse(status, &failure.message)
    });
    answer(template, response)
}

/// Answers one request. Its work goes on when the client leaves: half an update is worse than a
/// whole one nobody waits for.
pub async fn answer(
    updater: Arc<Updater>,
    request: Request<Incoming>,
) -> Result<Response<Body>, Aborted> {
    let gone = CancellationToken::new();
    let _leaves = gone.clone().drop_guard();
    let work = tokio::spawn(async move {
        let (method, headers) = (request.method().clone(), request.headers().clone());
        let log = updater.log.clone();
        let work = routed(updater, request);
        logged(&log, method, &headers, &gone, work).await
    });
    work.await.map_err(|_| Aborted)
}
