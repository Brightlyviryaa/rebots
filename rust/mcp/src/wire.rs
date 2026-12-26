//! One connection to a tool server: what is asked, what comes back, and the streams that stay
//! open beside. Mirrors the transports of `@modelcontextprotocol/sdk` 1.32, and
//! `packages/adapters/src/mcp/mcp-request-mode.ts` where it changes what they send.

use std::collections::{HashMap, HashSet};
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use http::StatusCode;
use http::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use rakazo_core::failure::{Failure, Kind};
use rakazo_core::js;
use rakazo_core::locks::hold;
use rakazo_core::logging::inherit;
use serde_json::{Map, Value, json};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};
use tokio::time::{Instant, sleep, timeout_at};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::answer::{EVENTS, Reader};
use crate::challenge::Challenge;
use crate::events::{Event, Events};
use crate::failure::{SSE, http, not_http, protocol, unauthorized, wrong_address};
use crate::fetcher::Fetcher;
use crate::header_params::can_be_sent;
use crate::message::{self, Message};
use crate::oauth::endpoint::Asks;
use crate::oauth::flow::{self, Ask, Outcome, Wanted};
use crate::oauth::sign_in::SignIn;
use crate::remote::{Asked, header_value};
use crate::request_mode::Decoration;

const SESSION: HeaderName = HeaderName::from_static("mcp-session-id");
const VERSION: HeaderName = HeaderName::from_static("mcp-protocol-version");
const LAST_EVENT: HeaderName = HeaderName::from_static("last-event-id");
const BOTH: &str = "application/json, text/event-stream";

/// How often a stream that ended early is opened again.
const REOPENS: i32 = 2;
/// How many answers to a server's own requests may be under way.
const REPLIES: usize = 8;
const TIMED_OUT: i64 = -32001;

/// Why nobody waits for an answer any longer.
#[derive(Clone, Copy)]
pub enum Late {
    /// The answer took longer than answers may take.
    Answer,
    /// The connection had to be ready by now.
    Connection,
}

type Work = Pin<Box<dyn Future<Output = ()> + Send>>;
type Answered = Result<Map<String, Value>, Failure>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Streamable,
    /// The older way: one stream for all answers, and another address to ask at.
    Events,
}

#[derive(Default)]
pub(crate) struct State {
    next: u64,
    waiting: HashMap<u64, oneshot::Sender<Answered>>,
    /// Requests for a list of tools, whose headers have to be ones that can be sent.
    lists: HashSet<u64>,
    /// Whether requests about tools are complete in themselves.
    pub is_single: bool,
    session: Option<HeaderValue>,
    version: Option<&'static str>,
    /// How long the server wants people to wait before they open a stream again.
    retry: Option<u64>,
    /// Where the server says who signs people in, and with which rights.
    ask: Ask,
    has_signed_in: bool,
    asked_for_more: Option<String>,
    /// Where to ask, once a server of the older way has said so.
    address: Option<Url>,
}

pub(crate) struct Wire {
    pub fetcher: Arc<Fetcher>,
    endpoint: Url,
    kind: Transport,
    pub decoration: Decoration,
    pub sign_in: Option<Arc<SignIn>>,
    state: Mutex<State>,
    replies: Arc<Semaphore>,
    stop: CancellationToken,
}

/// A request that waits for its answer.
struct Waiting<'a> {
    wire: &'a Wire,
    id: u64,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        let mut state = self.wire.state();
        state.waiting.remove(&self.id);
        state.lists.remove(&self.id);
    }
}

/// What a stream had said when it ended.
#[derive(Default)]
struct Ended {
    last: Option<String>,
    has_answered: bool,
}

/// Why a stream of the older way did not open, and whether it is tried again.
struct Unopened {
    failure: Failure,
    is_over: bool,
}

fn of_events(status: Option<u16>, message: &str) -> Failure {
    let failure = Failure::named(SSE, format!("SSE error: {message}"));
    Failure { status, ..failure }
}

/// A failure with the ones that caused it, as `eventsource` tells it.
fn flat(failure: &Failure) -> String {
    match &failure.cause {
        Some(cause) => {
            let name = match failure.kind {
                Kind::Named(name) => name,
                _ => failure.name(),
            };
            format!("{name}: {}: {}", failure.message, flat(cause))
        }
        None => failure.message.clone(),
    }
}

impl Wire {
    pub fn new(
        fetcher: Arc<Fetcher>,
        endpoint: Url,
        kind: Transport,
        decoration: Decoration,
        sign_in: Option<Arc<SignIn>>,
    ) -> Arc<Self> {
        Arc::new(Self {
            fetcher,
            endpoint,
            kind,
            decoration,
            sign_in,
            state: Mutex::default(),
            replies: Arc::new(Semaphore::new(REPLIES)),
            stop: CancellationToken::new(),
        })
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        hold(&self.state)
    }

    pub fn endpoint(&self) -> &Url {
        &self.endpoint
    }

    pub fn kind(&self) -> Transport {
        self.kind
    }

    pub fn stop(&self) -> CancellationToken {
        self.stop.clone()
    }

    pub fn speaks(&self, version: &'static str) {
        self.state().version = Some(version);
    }

    /// Does something beside, for as long as the connection is open.
    fn beside(&self, work: Work) {
        let stop = self.stop.clone();
        tokio::spawn(inherit(async move {
            tokio::select! {
                () = stop.cancelled() => {}
                () = work => {}
            }
        }));
    }

    /// Sends a message that nothing waits for, and gives up its place once it is sent.
    fn tell(self: &Arc<Self>, message: Value, place: Option<OwnedSemaphorePermit>) {
        let wire = self.clone();
        self.beside(Box::pin(async move {
            // Whether it arrived is known to nobody, and changes nothing.
            let _ = wire.post(&message).await;
            drop(place);
        }));
    }

    /// Takes a message of the server, and gives the answer it wants, if any.
    fn take(&self, message: Message) -> Option<Value> {
        let resolve = |id: &Value, answer: Answered| {
            let id = match id {
                Value::String(text) => js::parse_number(text),
                id => id.as_f64(),
            };
            let id = id.and_then(js::safe_integer);
            let id = id.and_then(|id| u64::try_from(id).ok());
            let mut state = self.state();
            if let Some(waiting) = id.and_then(|id| state.waiting.remove(&id)) {
                // Nobody waits any longer when this fails.
                let _ = waiting.send(answer);
            }
        };
        match message {
            Message::Result { id, mut result } => {
                let is_list = id.as_u64().is_some_and(|id| self.state().lists.remove(&id));
                if let Some(Value::Array(tools)) = result.get_mut("tools").filter(|_| is_list) {
                    tools.retain(|tool| self.can_be_called(tool));
                }
                resolve(&id, Ok(result));
                None
            }
            Message::Error {
                id, code, message, ..
            } => {
                resolve(&id?, Err(protocol(code, message)));
                None
            }
            Message::Notification { .. } => None,
            Message::Request { id, method, params } => Some(match method.as_str() {
                "ping" => message::result(&id, json!({})),
                "elicitation/create" if self.decoration.asks() => {
                    if params.get("mode").and_then(Value::as_str) == Some("url") {
                        let refusal = "MCP error -32602: Client does not support URL-mode elicitation requests";
                        return Some(message::error(&id, -32602, refusal));
                    }
                    let fields = [("reason", "nobody_to_ask".into()), ("owner", "".into())];
                    let log = &self.fetcher.network().log;
                    log.info("mcp.elicitation.declined", &fields);
                    message::result(&id, json!({ "action": "decline" }))
                }
                _ => message::error(&id, -32601, "Method not found"),
            }),
        }
    }

    fn can_be_called(&self, tool: &Value) -> bool {
        let Some(name) = tool.get("name").and_then(Value::as_str) else {
            return true;
        };
        let can = tool.get("inputSchema").is_none_or(can_be_sent);
        if !can {
            let log = &self.fetcher.network().log;
            log.warn(
                "mcp.tool.header_annotation_invalid",
                &[("tool", name.into())],
            );
        }
        can
    }

    /// Takes a message, and answers it beside. A server that asks faster than it takes the
    /// answers has to wait.
    async fn receive(self: &Arc<Self>, message: Message) {
        let Some(reply) = self.take(message) else {
            return;
        };
        if let Ok(place) = self.replies.clone().acquire_owned().await {
            self.tell(reply, Some(place));
        }
    }

    /// The headers of every request: who asks, in which session, and what the person gave.
    async fn headers(&self) -> Result<HeaderMap, Failure> {
        let mut headers = HeaderMap::new();
        if let Some(sign_in) = &self.sign_in
            && let Some(token) = sign_in.token().await
        {
            let bearer = header_value(&format!("Bearer {}", token.reveal()))?;
            headers.insert(AUTHORIZATION, bearer);
        }
        {
            let state = self.state();
            headers.extend(state.session.clone().map(|session| (SESSION, session)));
            let version = state.version.map(HeaderValue::from_static);
            headers.extend(version.map(|version| (VERSION, version)));
        }
        for (name, value) in self.fetcher.given() {
            headers.insert(name, value.clone());
        }
        Ok(headers)
    }

    /// Has the person signed in again, or fails when that takes the person.
    async fn sign_in(&self, sign_in: &SignIn, with_given: bool) -> Result<(), Failure> {
        let ask = self.state().ask.clone();
        let asks = Asks {
            fetcher: &self.fetcher,
            with_given,
        };
        let wanted = Wanted {
            server: &self.endpoint,
            ask: &ask,
            code: None,
        };
        match flow::sign_in(sign_in, &asks, &wanted).await? {
            Outcome::SignedIn => Ok(()),
            Outcome::Sent => Err(unauthorized()),
        }
    }

    async fn post(self: &Arc<Self>, message: &Value) -> Result<(), Failure> {
        match self.kind {
            Transport::Streamable => self.post_once_or_more(message).await,
            Transport::Events => self.post_beside(message).await,
        }
    }

    async fn post_once_or_more(self: &Arc<Self>, message: &Value) -> Result<(), Failure> {
        let has = |name: &str| message.get(name).is_some();
        let is_request = has("method") && has("id");
        loop {
            let mut headers = self.headers().await?;
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            headers.insert(ACCEPT, HeaderValue::from_static(BOTH));
            let is_single = self.state().is_single;
            let changed = is_single.then(|| self.decoration.apply(message, &mut headers));
            let changed = changed.flatten();
            let id = message.get("id").and_then(Value::as_u64);
            if changed.is_some() {
                self.state().lists.extend(id);
            }
            let body = js::json_text(changed.as_ref().unwrap_or(message));
            let asked = Asked::post(self.endpoint.clone(), headers, body);
            let answer = self.fetcher.send(asked).await?;
            if let Some(session) = answer.headers.get(SESSION).filter(|it| !it.is_empty()) {
                self.state().session = Some(session.clone());
            }
            if !answer.is_ok() {
                if let Some(id) = id {
                    self.state().lists.remove(&id);
                }
                let status = answer.status;
                let challenge = Challenge::of(&answer);
                let said = answer.header(http::header::WWW_AUTHENTICATE);
                let text = answer.body.text().await;
                match &self.sign_in {
                    Some(sign_in) if status == StatusCode::UNAUTHORIZED => {
                        if self.state().has_signed_in {
                            let message = "Server returned 401 after successful authentication";
                            return Err(http(401, message));
                        }
                        self.state().ask = Ask {
                            metadata: challenge.metadata,
                            scope: challenge.scope,
                        };
                        self.sign_in(sign_in, true).await?;
                        self.state().has_signed_in = true;
                        continue;
                    }
                    Some(sign_in)
                        if status == StatusCode::FORBIDDEN
                            && challenge.error.as_deref() == Some("insufficient_scope") =>
                    {
                        {
                            let mut state = self.state();
                            if state.asked_for_more == said {
                                let message = "Server returned 403 after trying upscoping";
                                return Err(http(403, message));
                            }
                            state.asked_for_more = said;
                            let ask = &mut state.ask;
                            ask.scope = challenge.scope.or(ask.scope.take());
                            ask.metadata = challenge.metadata.or(ask.metadata.take());
                        }
                        self.sign_in(sign_in, false).await?;
                        continue;
                    }
                    _ => {
                        let text = text.unwrap_or_else(|_| "null".into());
                        let message = format!("Error POSTing to endpoint: {text}");
                        return Err(http(status.as_u16(), message));
                    }
                }
            }
            {
                let mut state = self.state();
                state.has_signed_in = false;
                state.asked_for_more = None;
            }
            if answer.status == StatusCode::ACCEPTED {
                let method = message.get("method").and_then(Value::as_str);
                if method == Some("notifications/initialized") {
                    self.listen(None);
                }
                return Ok(());
            }
            if !is_request {
                return Ok(());
            }
            return match answer.media_type().as_deref() {
                Some(EVENTS) => {
                    self.listen(Some(answer.body));
                    Ok(())
                }
                Some("application/json") => {
                    let messages = match message::json(&answer.body.text().await?)? {
                        Value::Array(messages) => messages,
                        message => vec![message],
                    };
                    let messages = messages.into_iter().map(Message::read);
                    let messages: Vec<Message> = messages.collect::<Result<_, _>>()?;
                    for message in messages {
                        self.receive(message).await;
                    }
                    Ok(())
                }
                _ => {
                    let kind = answer.header(CONTENT_TYPE);
                    let kind = kind.unwrap_or_else(|| "null".into());
                    Err(not_http(format!("Unexpected content type: {kind}")))
                }
            };
        }
    }

    /// Opens the stream for what the server says of its own accord. It need not have one.
    async fn open(&self, mut last: Option<String>) -> Result<Option<Reader>, Failure> {
        let mut has_signed_in = false;
        loop {
            let mut headers = self.headers().await?;
            headers.insert(ACCEPT, HeaderValue::from_static(EVENTS));
            if let Some(last) = &last {
                headers.insert(LAST_EVENT, header_value(last)?);
            }
            let asked = Asked {
                headers,
                ..Asked::get(self.endpoint.clone())
            };
            let answer = self.fetcher.send(asked).await?;
            return match (answer.status, &self.sign_in) {
                (StatusCode::NO_CONTENT | StatusCode::RESET_CONTENT, _) => Ok(None),
                (StatusCode::METHOD_NOT_ALLOWED, _) => Ok(None),
                (StatusCode::UNAUTHORIZED, Some(sign_in)) if !has_signed_in => {
                    self.sign_in(sign_in, true).await?;
                    has_signed_in = true;
                    last = None;
                    continue;
                }
                _ if answer.is_ok() => Ok(Some(answer.body)),
                (status, _) => {
                    let reason = status.canonical_reason().unwrap_or_default();
                    let message = format!("Failed to open SSE stream: {reason}");
                    Err(http(status.as_u16(), message))
                }
            };
        }
    }

    /// Reads a stream until it ends.
    async fn read(self: &Arc<Self>, body: Reader) -> Ended {
        let mut events = Events::new(body);
        let mut ended = Ended::default();
        while let Ok(Some(event)) = events.next().await {
            if let Some(retry) = events.retry() {
                self.state().retry = Some(retry);
            }
            let Event { id, name, data } = event;
            if let Some(id) = id.filter(|id| !id.is_empty()) {
                ended.last = Some(id);
            }
            if data.is_empty() || name.is_some_and(|name| name != "message") {
                continue;
            }
            // What cannot be read answers nothing, and the request goes on waiting.
            let Ok(message) = message::json(&data).and_then(Message::read) else {
                continue;
            };
            ended.has_answered |= matches!(message, Message::Result { .. });
            self.receive(message).await;
        }
        ended
    }

    async fn reopen(&self, last: Option<String>) -> Option<Reader> {
        for attempt in 0..REOPENS {
            let usual = Duration::from_secs_f64(1.5_f64.powi(attempt));
            let retry = self.state().retry.map(Duration::from_millis);
            sleep(retry.unwrap_or(usual)).await;
            if let Ok(opened) = self.open(last.clone()).await {
                return opened;
            }
        }
        None
    }

    /// Reads a stream beside: the one that answers a request, or the server's own. One that
    /// ends too early is opened again.
    fn listen(self: &Arc<Self>, answer: Option<Reader>) {
        let wire = self.clone();
        self.beside(Box::pin(async move {
            let mut can_reopen = answer.is_none();
            let mut body = match answer {
                Some(body) => body,
                None => match wire.open(None).await {
                    Ok(Some(body)) => body,
                    _ => return,
                },
            };
            loop {
                let ended = wire.read(body).await;
                if ended.has_answered || !(can_reopen || ended.last.is_some()) {
                    return;
                }
                let Some(next) = wire.reopen(ended.last).await else {
                    return;
                };
                (body, can_reopen) = (next, true);
            }
        }));
    }

    async fn post_beside(&self, message: &Value) -> Result<(), Failure> {
        loop {
            let address = self.state().address.clone();
            let address = address.ok_or_else(|| Failure::new("Not connected"))?;
            let mut headers = self.headers().await?;
            headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
            let asked = Asked::post(address, headers, js::json_text(message));
            let answer = self.fetcher.send(asked).await?;
            if answer.is_ok() {
                return Ok(());
            }
            let status = answer.status;
            let challenge = Challenge::of(&answer);
            let text = answer.body.text().await;
            if let Some(sign_in) = self.sign_in.as_ref()
                && status == StatusCode::UNAUTHORIZED
                && !std::mem::replace(&mut self.state().has_signed_in, true)
            {
                self.state().ask = Ask {
                    metadata: challenge.metadata,
                    scope: challenge.scope,
                };
                self.sign_in(sign_in, true).await?;
                continue;
            }
            let (status, text) = (status.as_u16(), text.unwrap_or_else(|_| "null".into()));
            return Err(Failure::new(format!(
                "Error POSTing to endpoint (HTTP {status}): {text}"
            )));
        }
    }

    async fn open_events(&self) -> Result<Reader, Unopened> {
        let mut has_signed_in = false;
        let over = |failure| Unopened {
            failure,
            is_over: true,
        };
        loop {
            let headers = self.headers().await;
            let headers = headers.map(|mut headers| {
                headers.insert(ACCEPT, HeaderValue::from_static(EVENTS));
                headers
            });
            let answer = match headers {
                Ok(headers) => {
                    let asked = Asked {
                        headers,
                        ..Asked::get(self.endpoint.clone())
                    };
                    self.fetcher.send(asked).await
                }
                Err(failure) => Err(failure),
            };
            let answer = answer.map_err(|failure| Unopened {
                failure: of_events(None, &flat(&failure)).caused_by(failure),
                is_over: false,
            })?;
            let status = answer.status.as_u16();
            if status == 401
                && let Some(sign_in) = self.sign_in.as_ref().filter(|_| !has_signed_in)
            {
                if answer.header(http::header::WWW_AUTHENTICATE).is_some() {
                    let challenge = Challenge::of(&answer);
                    self.state().ask = Ask {
                        metadata: challenge.metadata,
                        scope: challenge.scope,
                    };
                }
                self.sign_in(sign_in, true).await.map_err(over)?;
                has_signed_in = true;
                continue;
            }
            let kind = answer.header(CONTENT_TYPE).unwrap_or_default();
            let message = match status {
                204 => "Server sent HTTP 204, not reconnecting".into(),
                200 if kind.starts_with(EVENTS) => return Ok(answer.body),
                200 => "Invalid content type, expected \"text/event-stream\"".into(),
                _ => format!("Non-200 status code ({status})"),
            };
            return Err(over(of_events(Some(status), &message)));
        }
    }

    /// Learns from an event where to ask.
    fn learn_address(&self, given: &str) -> Result<(), Failure> {
        let address = self.endpoint.join(given);
        let address = address.map_err(|_| wrong_address())?;
        if address.origin() != self.endpoint.origin() {
            let origin = address.origin().ascii_serialization();
            return Err(Failure::new(format!(
                "Endpoint origin does not match connection origin: {origin}"
            )));
        }
        self.state().address = Some(address);
        Ok(())
    }

    /// Opens the one stream of the older way, and waits until it says where to ask.
    pub async fn start(self: &Arc<Self>) -> Result<(), Failure> {
        let (ready, is_ready) = oneshot::channel();
        let wire = self.clone();
        self.beside(Box::pin(async move {
            let mut ready = Some(ready);
            let mut wait = Duration::from_secs(3);
            loop {
                let failure = match wire.open_events().await {
                    Ok(body) => {
                        let mut events = Events::new(body);
                        while let Ok(Some(event)) = events.next().await {
                            wait = events.retry().map_or(wait, Duration::from_millis);
                            if event.name.as_deref() == Some("endpoint") {
                                let learned = wire.learn_address(&event.data);
                                let is_wrong = learned.is_err();
                                if let Some(ready) = ready.take() {
                                    let _ = ready.send(learned);
                                }
                                if is_wrong {
                                    return wire.stop.cancel();
                                }
                            } else if event.name.is_none_or(|name| name == "message")
                                && let Ok(message) =
                                    message::json(&event.data).and_then(Message::read)
                            {
                                wire.receive(message).await;
                            }
                        }
                        of_events(None, "undefined")
                    }
                    Err(unopened) if unopened.is_over => {
                        if let Some(ready) = ready.take() {
                            let _ = ready.send(Err(unopened.failure));
                        }
                        return;
                    }
                    Err(unopened) => unopened.failure,
                };
                if let Some(ready) = ready.take() {
                    let _ = ready.send(Err(failure));
                    return;
                }
                sleep(wait).await;
            }
        }));
        let closed = |_| protocol(-32000, "Connection closed");
        is_ready.await.map_err(closed)?
    }

    /// Asks the server, and waits for its answer until then.
    pub async fn request(
        self: &Arc<Self>,
        method: &str,
        params: Option<Map<String, Value>>,
        until: Instant,
        late: Late,
    ) -> Answered {
        let (answer, is_answered) = oneshot::channel();
        let id = {
            let mut state = self.state();
            let id = state.next;
            state.next += 1;
            state.waiting.insert(id, answer);
            id
        };
        let _waiting = Waiting { wire: self, id };
        let request = message::request(id, method, params);
        let work = async {
            self.post(&request).await?;
            let closed = |_| protocol(-32000, "Connection closed");
            is_answered.await.map_err(closed)?
        };
        let answered = tokio::select! {
            () = self.stop.cancelled() => return Err(protocol(-32000, "Connection closed")),
            answered = timeout_at(until, work) => answered,
        };
        answered.unwrap_or_else(|_| {
            const LATE: &str = "TimeoutError: The operation was aborted due to timeout";
            let failure = match late {
                Late::Answer => protocol(TIMED_OUT, "Request timed out"),
                Late::Connection => protocol(TIMED_OUT, LATE),
            };
            let reason = match late {
                Late::Answer => format!("McpError: {}", failure.message),
                Late::Connection => LATE.into(),
            };
            self.tell(
                json!({
                    "jsonrpc": "2.0",
                    "method": "notifications/cancelled",
                    "params": { "requestId": id, "reason": reason },
                }),
                None,
            );
            Err(failure)
        })
    }

    /// Tells the server something, and waits until it has taken it.
    pub async fn notify(self: &Arc<Self>, method: &str, until: Instant) -> Result<(), Failure> {
        let message = json!({ "method": method, "jsonrpc": "2.0" });
        let sent = timeout_at(until, self.post(&message)).await;
        sent.unwrap_or_else(|_| Err(Failure::new("The operation was aborted due to timeout")))
    }
}
