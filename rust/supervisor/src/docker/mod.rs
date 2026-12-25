//! The part of the Docker Engine API the supervisor uses. Answers stay JSON, and failures read as
//! dockerode words them, because callers and the API match on that text.

mod connect;
mod frames;
mod stream;

use std::time::Duration;

use bytes::Bytes;
use http::header::{CONNECTION, CONTENT_LENGTH, CONTENT_TYPE, HOST, UPGRADE};
use http::{HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::BodyExt;
use hyper::body::Incoming;
use hyper_util::rt::TokioIo;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use rakazo_core::body::{Body, OwnedTask, empty, full, read_limited};
use rakazo_core::failure::Failure;
use rakazo_core::js;
use serde_json::{Value, json};

pub use connect::{Target, connect_tcp, socket_path};
pub use frames::{Chunk, Demuxer, Source, demux};
pub use stream::{Attached, Frames, Lines};

/// The largest JSON answer read; a host with thousands of containers stays far below it.
const MAX_ANSWER_BYTES: usize = 64 * 1024 * 1024;
const COMPONENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Why a status is refused, by operation.
type Reasons = &'static [(u16, &'static str)];

const CONTAINER: Reasons = &[(404, "no such container"), (500, "server error")];
const START: Reasons = &[
    (304, "container already started"),
    (404, "no such container"),
    (500, "server error"),
];
const STOP: Reasons = &[
    (304, "container already stopped"),
    (404, "no such container"),
    (500, "server error"),
];
const REMOVE: Reasons = &[
    (400, "bad parameter"),
    (404, "no such container"),
    (500, "server error"),
];
const CREATE: Reasons = &[
    (400, "bad parameter"),
    (404, "no such container"),
    (406, "impossible to attach"),
    (500, "server error"),
];
const LIST: Reasons = &[(400, "bad parameter"), (500, "server error")];
const EXEC_CREATE: Reasons = &[
    (404, "no such container"),
    (409, "container stopped/paused"),
    (500, "server error"),
];
const EXEC_START: Reasons = &[
    (404, "no such exec"),
    (409, "container stopped/paused"),
    (500, "container not running"),
];
const EXEC_INSPECT: Reasons = &[(404, "no such exec"), (500, "server error")];
const NETWORK_CREATE: Reasons = &[(404, "driver not found"), (500, "server error")];
const NETWORK: Reasons = &[(404, "no such network"), (500, "server error")];
const NETWORK_REMOVE: Reasons = &[
    (404, "no such network"),
    (409, "conflict"),
    (500, "server error"),
];
const NETWORK_JOIN: Reasons = &[
    (404, "network or container is not found"),
    (500, "server error"),
];
const IMAGE: Reasons = &[(404, "no such image"), (500, "server error")];
const OTHER: Reasons = &[(500, "server error")];

pub struct Docker {
    target: Target,
    /// `DOCKER_CLIENT_TIMEOUT`: the longest Docker may stay silent.
    silence: Option<Duration>,
}

/// An answer whose body is still to be read. Dropping it closes the connection.
pub struct Answer {
    response: Response<Incoming>,
    connection: OwnedTask,
}

struct Ask {
    method: Method,
    path: String,
    body: Option<(&'static str, Bytes)>,
    hijack: bool,
}

impl Ask {
    fn get(path: String) -> Self {
        Self {
            method: Method::GET,
            path,
            body: None,
            hijack: false,
        }
    }

    fn post(path: String, body: &Value) -> Self {
        Self {
            method: Method::POST,
            path,
            body: Some(("application/json", body.to_string().into())),
            hijack: false,
        }
    }

    fn command(path: String) -> Self {
        Self {
            method: Method::POST,
            ..Self::get(path)
        }
    }

    fn delete(path: String) -> Self {
        Self {
            method: Method::DELETE,
            ..Self::get(path)
        }
    }
}

fn component(value: &str) -> String {
    utf8_percent_encode(value, COMPONENT).to_string()
}

/// A container's name or ID as one part of a path. Callers send IDs, and one holding `/` or `..`
/// would reach other parts of the Docker API.
fn container_path(id: &str, rest: &str) -> Result<String, Failure> {
    let mut bytes = id.bytes();
    let first = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphanumeric());
    if !first || !bytes.all(|byte| byte.is_ascii_alphanumeric() || b"_.-".contains(&byte)) {
        return Err(refusal(
            404,
            CONTAINER,
            &format!("No such container: {}", js::prefix(id, 200)),
        ));
    }
    Ok(format!("/containers/{id}{rest}"))
}

fn network_path(name: &str, rest: &str) -> String {
    format!("/networks/{}{rest}", component(name))
}

fn refusal(status: u16, reasons: Reasons, cause: &str) -> Failure {
    let reason = reasons
        .iter()
        .find(|(known, _)| *known == status)
        .map_or("unexpected", |(_, reason)| reason);
    Failure::new(format!("(HTTP code {status}) {reason} - {cause} ")).with_status(status)
}

fn lost(error: &hyper::Error) -> Failure {
    if error.is_incomplete_message() || error.is_canceled() || error.is_closed() {
        return Failure::new("socket hang up").with_code("ECONNRESET");
    }
    match rakazo_core::logging::error_code(error) {
        "UNKNOWN" => Failure::new(error.to_string()),
        code => Failure::new(format!("read {code}")).with_code(code),
    }
}

impl Docker {
    pub fn new(target: Target, silence: Option<Duration>) -> Self {
        Self { target, silence }
    }

    /// Waits for Docker's next move no longer than the configured timeout.
    async fn patient<T>(&self, wait: impl Future<Output = T>) -> Result<T, Failure> {
        match self.silence {
            None => Ok(wait.await),
            Some(limit) => tokio::time::timeout(limit, wait)
                .await
                .map_err(|_| Failure::new("socket hang up").with_code("ECONNRESET")),
        }
    }

    /// Every request has its own connection, so ending one ends exactly that request.
    async fn send(&self, ask: Ask) -> Result<Answer, Failure> {
        let io = self.patient(self.target.connect()).await??;
        let (mut sender, connection) = hyper::client::conn::http1::Builder::new()
            .handshake::<_, Body>(TokioIo::new(io))
            .await
            .map_err(|error| lost(&error))?;
        let connection = OwnedTask::spawn(async move {
            // A failure reaches the request as its own.
            let _ = connection.with_upgrades().await;
        });
        let mut request = Request::builder()
            .method(ask.method)
            .uri(ask.path)
            .header(HOST, self.target.authority());
        let body = match ask.body {
            Some((kind, bytes)) => {
                request = request
                    .header(CONTENT_TYPE, kind)
                    .header(CONTENT_LENGTH, bytes.len());
                full(bytes)
            }
            None => empty(),
        };
        if ask.hijack {
            request = request
                .header(CONNECTION, HeaderValue::from_static("Upgrade"))
                .header(UPGRADE, HeaderValue::from_static("tcp"));
        }
        let request = request
            .body(body)
            .map_err(|error| Failure::new(error.to_string()))?;
        let response = self
            .patient(sender.send_request(request))
            .await?
            .map_err(|error| lost(&error))?;
        Ok(Answer {
            response,
            connection,
        })
    }

    async fn text(&self, answer: Answer) -> Result<String, Failure> {
        let Answer {
            response,
            connection: _connection,
        } = answer;
        let body = self
            .patient(read_limited(response.into_body(), MAX_ANSWER_BYTES))
            .await?
            .map_err(|error| match error.downcast_ref::<hyper::Error>() {
                Some(error) => lost(error),
                None => Failure::new("Docker's answer is too large"),
            })?;
        Ok(String::from_utf8_lossy(&body).into_owned())
    }

    /// Sends a request and refuses an answer that is no success.
    async fn open(&self, ask: Ask, reasons: Reasons) -> Result<Answer, Failure> {
        let answer = self.send(ask).await?;
        let status = answer.response.status();
        if status.is_success() || status == StatusCode::SWITCHING_PROTOCOLS {
            return Ok(answer);
        }
        let text = self.text(answer).await?;
        let json: Option<Value> = js::parse_json(&text).ok();
        let said = ["message", "error"].iter().find_map(|key| {
            let said = json.as_ref()?.get(key)?.as_str()?;
            (!said.is_empty()).then_some(said)
        });
        Err(refusal(status.as_u16(), reasons, said.unwrap_or(&text)))
    }

    async fn call(&self, ask: Ask, reasons: Reasons) -> Result<Value, Failure> {
        let answer = self.open(ask, reasons).await?;
        let text = self.text(answer).await?;
        Ok(js::parse_json(&text).unwrap_or(Value::Null))
    }

    async fn list(&self, path: &str, all: bool, filters: &Value) -> Result<Vec<Value>, Failure> {
        let mut query = Vec::new();
        if all {
            query.push("all=true".to_owned());
        }
        if !filters.is_null() {
            query.push(format!("filters={}", component(&filters.to_string())));
        }
        let mut path = path.to_owned();
        if !query.is_empty() {
            path = format!("{path}?{}", query.join("&"));
        }
        match self.call(Ask::get(path), LIST).await? {
            Value::Array(items) => Ok(items),
            _ => Err(Failure::new("Docker did not answer with a list")),
        }
    }

    pub async fn containers(&self, all: bool, filters: &Value) -> Result<Vec<Value>, Failure> {
        self.list("/containers/json", all, filters).await
    }

    pub async fn networks(&self, filters: &Value) -> Result<Vec<Value>, Failure> {
        self.list("/networks", false, filters).await
    }

    pub async fn container(&self, id: &str) -> Result<Value, Failure> {
        let path = container_path(id, "/json")?;
        self.call(Ask::get(path), CONTAINER).await
    }

    /// Creates a container and returns its ID.
    pub async fn create_container(
        &self,
        name: Option<&str>,
        options: &Value,
    ) -> Result<String, Failure> {
        let mut path = "/containers/create".to_owned();
        if let Some(name) = name {
            path = format!("{path}?name={}", component(name));
        }
        let created = self.call(Ask::post(path, options), CREATE).await?;
        match created.get("Id").and_then(Value::as_str) {
            Some(id) => Ok(id.to_owned()),
            None => Err(Failure::new("Docker created a container without an ID")),
        }
    }

    pub async fn start(&self, id: &str) -> Result<(), Failure> {
        let ask = Ask::command(container_path(id, "/start")?);
        self.call(ask, START).await.map(drop)
    }

    /// `grace` is how many seconds the container has to exit before Docker kills it.
    pub async fn stop(&self, id: &str, grace: Option<u32>) -> Result<(), Failure> {
        let rest = grace.map_or_else(|| "/stop".into(), |seconds| format!("/stop?t={seconds}"));
        let ask = Ask::command(container_path(id, &rest)?);
        self.call(ask, STOP).await.map(drop)
    }

    pub async fn restart(&self, id: &str) -> Result<(), Failure> {
        let ask = Ask::command(container_path(id, "/restart")?);
        self.call(ask, CONTAINER).await.map(drop)
    }

    pub async fn kill(&self, id: &str) -> Result<(), Failure> {
        let ask = Ask::command(container_path(id, "/kill")?);
        self.call(ask, CONTAINER).await.map(drop)
    }

    pub async fn remove(&self, id: &str, force: bool) -> Result<(), Failure> {
        let ask = Ask::delete(container_path(id, if force { "?force=true" } else { "" })?);
        self.call(ask, REMOVE).await.map(drop)
    }

    /// Waits for a container to exit.
    pub async fn wait(&self, id: &str) -> Result<Option<i64>, Failure> {
        let ask = Ask::command(container_path(id, "/wait")?);
        let ended = self.call(ask, REMOVE).await?;
        Ok(ended.get("StatusCode").and_then(Value::as_i64))
    }

    pub async fn stats(&self, id: &str) -> Result<Value, Failure> {
        let path = container_path(id, "/stats?stream=false&one-shot=true")?;
        self.call(Ask::get(path), CONTAINER).await
    }

    pub async fn create_exec(&self, id: &str, options: &Value) -> Result<String, Failure> {
        let ask = Ask::post(container_path(id, "/exec")?, options);
        let created = self.call(ask, EXEC_CREATE).await?;
        match created.get("Id").and_then(Value::as_str) {
            Some(id) => Ok(id.to_owned()),
            None => Err(Failure::new("Docker created an exec without an ID")),
        }
    }

    /// Starts an exec and takes over its connection.
    pub async fn start_exec(&self, exec: &str, stdin: bool) -> Result<Attached, Failure> {
        let options = json!({ "hijack": true, "stdin": stdin });
        let ask = Ask {
            hijack: true,
            ..Ask::post(format!("/exec/{}/start", component(exec)), &options)
        };
        let mut answer = self.open(ask, EXEC_START).await?;
        if answer.response.status() != StatusCode::SWITCHING_PROTOCOLS {
            return Ok(Attached::reading(Frames::new(answer, self.silence)));
        }
        let upgraded = hyper::upgrade::on(&mut answer.response)
            .await
            .map_err(|error| lost(&error))?;
        Ok(Attached::taken(TokioIo::new(upgraded), self.silence))
    }

    /// The status an ended exec exited with.
    pub async fn exec_status(&self, exec: &str) -> Result<i64, Failure> {
        let ask = Ask::get(format!("/exec/{}/json", component(exec)));
        let info = self.call(ask, EXEC_INSPECT).await?;
        Ok(info.get("ExitCode").and_then(Value::as_i64).unwrap_or(0))
    }

    pub async fn network(&self, name: &str) -> Result<Value, Failure> {
        self.call(Ask::get(network_path(name, "")), NETWORK).await
    }

    /// Creates a network and returns its ID.
    pub async fn create_network(&self, options: &Value) -> Result<String, Failure> {
        let ask = Ask::post("/networks/create".into(), options);
        let created = self.call(ask, NETWORK_CREATE).await?;
        match created.get("Id").and_then(Value::as_str) {
            Some(id) => Ok(id.to_owned()),
            None => Err(Failure::new("Docker created a network without an ID")),
        }
    }

    pub async fn remove_network(&self, name: &str) -> Result<(), Failure> {
        let ask = Ask::delete(network_path(name, ""));
        self.call(ask, NETWORK_REMOVE).await.map(drop)
    }

    pub async fn connect(&self, network: &str, options: &Value) -> Result<(), Failure> {
        let ask = Ask::post(network_path(network, "/connect"), options);
        self.call(ask, NETWORK_JOIN).await.map(drop)
    }

    pub async fn disconnect(
        &self,
        network: &str,
        container: &str,
        force: bool,
    ) -> Result<(), Failure> {
        let mut options = json!({ "Container": container });
        if let Some(options) = options.as_object_mut().filter(|_| force) {
            options.insert("Force".into(), true.into());
        }
        let ask = Ask::post(network_path(network, "/disconnect"), &options);
        self.call(ask, NETWORK_JOIN).await.map(drop)
    }

    pub async fn image(&self, name: &str) -> Result<Value, Failure> {
        self.call(Ask::get(format!("/images/{name}/json")), IMAGE)
            .await
    }

    /// Pulls an image; the lines say how it goes, and that it failed.
    pub async fn pull(&self, image: &str) -> Result<Lines, Failure> {
        let (name, tag) = repository_tag(image);
        let path = format!(
            "/images/create?fromImage={}&tag={}",
            component(name),
            component(tag.unwrap_or("latest"))
        );
        let answer = self.open(Ask::command(path), OTHER).await?;
        Ok(Lines::new(Frames::new(answer, self.silence)))
    }

    /// Builds `image` from a gzipped tar with BuildKit.
    pub async fn build(&self, image: &str, context: Bytes) -> Result<Lines, Failure> {
        let ask = Ask {
            method: Method::POST,
            path: format!("/build?t={}&version=2", component(image)),
            body: Some(("application/tar", context)),
            hijack: false,
        };
        let answer = self.open(ask, OTHER).await?;
        Ok(Lines::new(Frames::new(answer, self.silence)))
    }

    pub async fn events(&self, filters: &Value) -> Result<Lines, Failure> {
        let path = format!("/events?filters={}", component(&filters.to_string()));
        let answer = self.open(Ask::get(path), OTHER).await?;
        Ok(Lines::new(Frames::new(answer, self.silence)))
    }

    /// The newest API version the daemon speaks.
    pub async fn api_version(&self) -> Result<String, Failure> {
        let version = self.call(Ask::get("/version".into()), OTHER).await?;
        let version = version.get("ApiVersion").and_then(Value::as_str);
        Ok(version.unwrap_or_default().to_owned())
    }
}

/// `ghcr.io:443/a/b:tag` is `ghcr.io:443/a/b` and `tag`; a digest counts as the tag.
fn repository_tag(image: &str) -> (&str, Option<&str>) {
    let split = image.split_once('@').or_else(|| image.rsplit_once(':'));
    match split {
        Some((name, tag)) if !tag.contains('/') => (name, Some(tag)),
        _ => (image, None),
    }
}

impl Frames {
    fn new(answer: Answer, silence: Option<Duration>) -> Self {
        let Answer {
            response,
            connection,
        } = answer;
        Self::reading(response.into_body(), connection, silence)
    }
}

/// The next piece of a streamed answer.
async fn next_piece(body: &mut Incoming) -> Option<Result<Bytes, Failure>> {
    loop {
        match body.frame().await? {
            Ok(frame) => {
                if let Ok(data) = frame.into_data() {
                    return Some(Ok(data));
                }
            }
            Err(error) => return Some(Err(lost(&error))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_container_id_inside_its_path() {
        assert_eq!(
            container_path("abc_1.x-2", "/json").unwrap(),
            "/containers/abc_1.x-2/json"
        );
        for id in ["", "..", "../images", "a/b", "a?b", "a%2f", "-a", "é"] {
            let refused = container_path(id, "/json").unwrap_err();
            assert_eq!(refused.status, Some(404), "{id}");
        }
    }

    #[test]
    fn splits_an_image_name_as_dockerode_does() {
        assert_eq!(repository_tag("a/b"), ("a/b", None));
        assert_eq!(repository_tag("h:5000/b"), ("h:5000/b", None));
        assert_eq!(repository_tag("h:5000/b:v1"), ("h:5000/b", Some("v1")));
        assert_eq!(repository_tag("a/b@sha256:0"), ("a/b", Some("sha256:0")));
    }
}
