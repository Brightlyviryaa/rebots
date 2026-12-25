//! The HTTP interface the API uses. Every path but `/health` needs the service token.

mod computers;
mod files;
mod screens;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use bytes::Bytes;
use http::header::{CONNECTION, CONTENT_LENGTH, CONTENT_TYPE};
use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::LengthLimitError;
use hyper::body::Incoming;
use percent_encoding::percent_decode_str;
use rakazo_core::body::{Body, Deadline, empty, full, read_limited};
use rakazo_core::failure::Failure;
use rakazo_core::js::{length, parse_json, prefix};
use rakazo_core::logging::mark_request_failure;
use rakazo_core::logging::request::{Answer, logged};
use rakazo_core::secrets::bearer_matches;
use rakazo_core::serve::Aborted;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::app::App;
use crate::check::Invalid;
use crate::exec::Command;
use crate::screens::Identity;

const MAX_REQUEST_BYTES: usize = 1024 * 1024;
/// Room for the JSON around a file's content.
const FILE_ENVELOPE_BYTES: usize = 64 * 1024;
/// How long a body may take to arrive.
const BODY_LIMIT: Duration = Duration::from_secs(300);
/// A command's output can fill an error message; a log line keeps this much of it.
const MAX_LOGGED_CHARS: usize = 500;

/// Ends a handler early.
enum Stop {
    Answer(Response<Body>),
    /// Nothing the caller can act on: answered as an internal error and logged.
    Thrown(Failure),
}

type Handled = Result<Response<Body>, Stop>;

impl From<Response<Body>> for Stop {
    fn from(response: Response<Body>) -> Self {
        Self::Answer(response)
    }
}

impl From<Invalid> for Stop {
    fn from(_: Invalid) -> Self {
        Self::Thrown(Failure::new("The request body is not valid"))
    }
}

struct Call {
    app: Arc<App>,
    headers: HeaderMap,
    query: String,
    body: Bytes,
    /// Cancelled when the client leaves before its answer.
    gone: CancellationToken,
    /// The computer the path names.
    id: String,
}

#[derive(Clone, Copy)]
enum Route {
    Health,
    Egress,
    Create,
    Computer,
    Delete,
    Exec,
    Browser,
    Observe,
    Actions,
    ReadFiles,
    WriteFile,
    Screen,
    ReleaseScreen,
    ScreenMode,
    Terminal,
    Input,
    Stop,
}

impl Route {
    fn template(self) -> &'static str {
        match self {
            Self::Health => "/health",
            Self::Egress => "/diagnostics/egress",
            Self::Create => "/computers",
            Self::Computer | Self::Delete => "/computers/:id",
            Self::Exec => "/computers/:id/exec",
            Self::Browser => "/computers/:id/browser",
            Self::Observe => "/computers/:id/observe",
            Self::Actions => "/computers/:id/actions",
            Self::ReadFiles | Self::WriteFile => "/computers/:id/files",
            Self::Screen | Self::ReleaseScreen => "/computers/:id/screen",
            Self::ScreenMode => "/computers/:id/screen-mode",
            Self::Terminal => "/computers/:id/terminal",
            Self::Input => "/computers/:id/input",
            Self::Stop => "/computers/:id/stop",
        }
    }

    fn find(method: &Method, path: &str) -> Option<(Self, String)> {
        let get = method == Method::GET || method == Method::HEAD;
        let (post, delete) = (method == Method::POST, method == Method::DELETE);
        let alone = match path {
            "/health" if get => Some(Self::Health),
            "/diagnostics/egress" if get => Some(Self::Egress),
            "/computers" if post => Some(Self::Create),
            _ => None,
        };
        if let Some(route) = alone {
            return Some((route, String::new()));
        }
        let rest = path.strip_prefix("/computers/")?;
        let (id, action) = match rest.split_once('/') {
            Some((id, action)) => (id, Some(action)),
            None => (rest, None),
        };
        let route = match action {
            None if get => Self::Computer,
            None if delete => Self::Delete,
            Some("exec") if post => Self::Exec,
            Some("browser") if post => Self::Browser,
            Some("observe") if post => Self::Observe,
            Some("actions") if post => Self::Actions,
            Some("files") if get => Self::ReadFiles,
            Some("files") if post => Self::WriteFile,
            Some("screen") if get => Self::Screen,
            Some("screen") if delete => Self::ReleaseScreen,
            Some("screen-mode") if post => Self::ScreenMode,
            Some("terminal") if post => Self::Terminal,
            Some("input") if post => Self::Input,
            Some("stop") if post => Self::Stop,
            _ => return None,
        };
        let id = percent_decode_str(id).decode_utf8_lossy().into_owned();
        (!id.is_empty()).then_some((route, id))
    }
}

fn respond(status: StatusCode, kind: &'static str, body: impl Into<Bytes>) -> Response<Body> {
    let mut response = Response::new(full(body));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    response
}

fn text(status: StatusCode, body: impl Into<Bytes>) -> Response<Body> {
    respond(status, "text/plain; charset=UTF-8", body)
}

fn json(status: StatusCode, body: &Value) -> Response<Body> {
    respond(status, "application/json", body.to_string())
}

fn ok(body: &Value) -> Response<Body> {
    json(StatusCode::OK, body)
}

/// Answers with an error the caller is told.
fn refuse(status: StatusCode, error: &str) -> Response<Body> {
    json(status, &json!({ "error": error }))
}

/// Puts a failure the handler answers itself on the request's log line.
fn note(error: &Failure) {
    mark_request_failure(if length(&error.message) > MAX_LOGGED_CHARS {
        Failure::new(format!("{}…", prefix(&error.message, MAX_LOGGED_CHARS)))
    } else {
        error.clone()
    });
}

fn failed(status: StatusCode, error: &Failure) -> Response<Body> {
    note(error);
    refuse(status, &error.message)
}

fn too_large() -> Response<Body> {
    refuse(StatusCode::PAYLOAD_TOO_LARGE, "Request body is too large.")
}

impl Call {
    fn header(&self, name: &str) -> Option<String> {
        let values = self.headers.get_all(name).iter();
        // A header is bytes; Node reads each as the character with that number.
        let read = |value: &HeaderValue| value.as_bytes().iter().copied().map(char::from).collect();
        let values: Vec<String> = values.map(read).collect();
        (!values.is_empty()).then(|| values.join(", "))
    }

    /// Who the request acts for, as the API sends it.
    fn who(&self) -> Identity {
        Identity {
            bot: self.header("x-rakazo-bot-id"),
            space: self.header("x-rakazo-space-id"),
            screen: self.header("x-rakazo-screen-id"),
            lease: self.header("x-rakazo-screen-lease-id"),
        }
    }

    fn is_set(&self, header: &str) -> bool {
        self.header(header).as_deref() == Some("1")
    }

    fn query(&self, name: &str) -> Option<String> {
        let mut pairs = url::form_urlencoded::parse(self.query.as_bytes());
        let found = pairs.find(|(key, _)| key == name);
        found.map(|(_, value)| value.into_owned())
    }

    /// The request's JSON.
    fn json(&mut self) -> Result<Value, Stop> {
        let bytes = std::mem::take(&mut self.body);
        let text = String::from_utf8_lossy(&bytes);
        parse_json(text.strip_prefix('\u{feff}').unwrap_or(&text))
            .map_err(|error| Stop::Thrown(error.into()))
    }

    async fn run(&self, command: Command) -> Result<crate::exec::Output, Failure> {
        self.app.run(&self.id, command).await
    }

    async fn handle(self, route: Route) -> Handled {
        match route {
            Route::Health => Ok(ok(&json!({ "ok": true, "image": self.app.settings.image }))),
            Route::Egress => {
                let report = self.app.egress.report(self.app.screen_network());
                Ok(text(StatusCode::OK, report))
            }
            Route::Create => self.create().await,
            Route::Computer => Ok(self.computer().await),
            Route::Delete => Ok(self.delete().await),
            Route::Exec => self.exec().await,
            Route::Browser => self.browser().await,
            Route::Observe => Ok(self.observe().await),
            Route::Actions => self.actions().await,
            Route::ReadFiles => Ok(self.read_files().await),
            Route::WriteFile => self.write_file().await,
            Route::Screen => Ok(self.screen().await),
            Route::ReleaseScreen => Ok(self.release_screen().await),
            Route::ScreenMode => self.screen_mode().await,
            Route::Terminal => self.terminal().await,
            Route::Input => self.input().await,
            Route::Stop => Ok(self.stop().await),
        }
    }
}

impl App {
    pub fn start_background_work(self: &Arc<Self>) {
        if self.egress.is_checked(self.screen_network()) {
            let app = self.clone();
            Self::spawn(async move {
                if let Err(error) = app.ensure_egress().await {
                    app.log.error("computer egress probe failed", &error, &[]);
                }
            });
        }
        Self::spawn(self.clone().reclaim_idle_networks());
        Self::spawn(self.clone().watch_web_peers());
    }

    fn body_limit(&self, method: &Method, path: &str) -> usize {
        let file = path.strip_prefix("/computers/").and_then(|rest| {
            let (id, action) = rest.split_once('/')?;
            (!id.is_empty() && matches!(action, "files" | "files/")).then_some(())
        });
        match file {
            Some(()) if method == Method::POST => {
                self.settings.max_file_content + FILE_ENVELOPE_BYTES
            }
            _ => MAX_REQUEST_BYTES,
        }
    }
}

/// The whole body, before anything is done for it.
async fn read_body(
    headers: &HeaderMap,
    body: Incoming,
    limit: usize,
) -> Result<Bytes, Response<Body>> {
    let declared = headers.get(CONTENT_LENGTH);
    let declared = declared.and_then(|length| length.to_str().ok()?.parse::<u64>().ok());
    if declared.is_some_and(|declared| declared > limit as u64) {
        return Err(too_large());
    }
    let (body, expired) = Deadline::new(body, BODY_LIMIT);
    read_limited(body, limit).await.map_err(|error| {
        if error.is::<LengthLimitError>() {
            return too_large();
        }
        let status = if expired.load(Ordering::Acquire) {
            StatusCode::REQUEST_TIMEOUT
        } else {
            StatusCode::BAD_REQUEST
        };
        let mut response = refuse(status, "The request body did not arrive.");
        let close = HeaderValue::from_static("close");
        response.headers_mut().insert(CONNECTION, close);
        response
    })
}

async fn routed(app: Arc<App>, request: Request<Incoming>, gone: CancellationToken) -> Answer {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path();
    let limited = path == "/computers" || path.starts_with("/computers/");
    let answer = |route, response| Answer {
        response,
        route,
        thrown: None,
    };
    // What the log calls a request that no route answered.
    let near = match path {
        "/computers" => Some("/computers"),
        _ => limited.then_some("/computers/*"),
    };
    let authorization = parts.headers.get(http::header::AUTHORIZATION);
    let authorized = bearer_matches(
        authorization.map(HeaderValue::as_bytes),
        &app.settings.token,
    );
    if path != "/health" && !authorized {
        return answer(None, refuse(StatusCode::UNAUTHORIZED, "unauthorized"));
    }
    let has_body = parts.method != Method::GET && parts.method != Method::HEAD;
    let body = if limited && has_body {
        let limit = app.body_limit(&parts.method, path);
        match read_body(&parts.headers, body, limit).await {
            Ok(body) => body,
            Err(response) => return answer(near, response),
        }
    } else {
        Bytes::new()
    };
    let Some((route, id)) = Route::find(&parts.method, path) else {
        return answer(near, text(StatusCode::NOT_FOUND, "404 Not Found"));
    };
    let call = Call {
        app,
        headers: parts.headers,
        query: parts.uri.query().unwrap_or_default().to_owned(),
        body,
        gone,
        id,
    };
    let template = Some(route.template());
    match call.handle(route).await {
        Ok(response) | Err(Stop::Answer(response)) => answer(template, response),
        Err(Stop::Thrown(error)) => Answer {
            thrown: Some(error),
            ..answer(
                template,
                text(StatusCode::INTERNAL_SERVER_ERROR, "Internal Server Error"),
            )
        },
    }
}

/// Answers one request. Its work goes on when the client leaves: a computer half made, or a screen
/// half set up, would be worse than one nobody asked for any more.
pub async fn answer(app: Arc<App>, request: Request<Incoming>) -> Result<Response<Body>, Aborted> {
    let gone = CancellationToken::new();
    let _leaves = gone.clone().drop_guard();
    let work = tokio::spawn(async move {
        let (method, headers) = (request.method().clone(), request.headers().clone());
        let log = app.log.clone();
        let work = routed(app, request, gone.clone());
        logged(&log, method, &headers, &gone, work).await
    });
    work.await.map_err(|_| Aborted)
}

fn redirect(to: &str) -> Response<Body> {
    let mut response = Response::new(empty());
    *response.status_mut() = StatusCode::FOUND;
    if let Ok(to) = HeaderValue::from_str(to) {
        response.headers_mut().insert(http::header::LOCATION, to);
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_routes_as_hono_does() {
        let find = |method: Method, path| {
            let (route, id) = Route::find(&method, path)?;
            Some((route.template(), id))
        };
        let id = |template, id: &str| Some((template, id.to_owned()));
        assert_eq!(find(Method::GET, "/health"), id("/health", ""));
        assert_eq!(find(Method::HEAD, "/health"), id("/health", ""));
        assert_eq!(find(Method::POST, "/health"), None);
        assert_eq!(find(Method::GET, "/computers"), None);
        assert_eq!(find(Method::GET, "/computers/"), None);
        assert_eq!(
            find(Method::GET, "/computers/a%20b"),
            id("/computers/:id", "a b")
        );
        assert_eq!(
            find(Method::DELETE, "/computers/a/screen"),
            id("/computers/:id/screen", "a")
        );
        assert_eq!(find(Method::POST, "/computers/a/exec/"), None);
        assert_eq!(find(Method::PUT, "/computers/a/exec"), None);
    }
}
