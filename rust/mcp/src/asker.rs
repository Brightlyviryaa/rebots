//! What every way of reaching a tool server shares: whom it is asked for, the session it keeps,
//! and signing in again where it wants that. Mirrors what the transports of
//! `@modelcontextprotocol/sdk` 1.32 do about `authProvider`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use futures_util::stream::{self, BoxStream, StreamExt};
use http::StatusCode;
use http::header::{
    AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue, WWW_AUTHENTICATE,
};
use rakazo_core::failure::Failure;
use rakazo_core::js;
use rakazo_core::locks::hold;
use rakazo_core::logging::Context;
use rakazo_malloc::return_free_memory;
use rmcp::model::{ClientJsonRpcMessage, RequestId, ServerJsonRpcMessage};
use serde_json::{Map, Value};
use sse_stream::{Error, Sse};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, SemaphorePermit};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::answer::{Answer, Reader};
use crate::challenge::Challenge;
use crate::events::Events;
use crate::failure::{http, unauthorized};
use crate::fetcher::Fetcher;
use crate::header_params::can_be_sent;
use crate::oauth::endpoint::Asks;
use crate::oauth::flow::{self, Ask, Outcome, Wanted};
use crate::oauth::sign_in::SignIn;
use crate::remote::header_value;

pub const JSON: HeaderValue = HeaderValue::from_static("application/json");
pub const SESSION: HeaderName = HeaderName::from_static("mcp-session-id");
/// How many of a server's own requests may be under way. One that asks faster than it takes
/// the answers has to wait, or what it asked would pile up here.
const REPLIES: usize = 8;
/// How much JSON is read at once, in KiB, by all who ask. Read, it takes thirty times the space.
const ROOM: usize = 16 * 1024;
/// What takes less is read right away.
const SMALL: usize = 256;
/// From here on it is worth giving the memory back.
const LARGE: usize = 1024;
static READING: Semaphore = Semaphore::const_new(ROOM);

#[derive(Default)]
struct State {
    session: Option<HeaderValue>,
    /// Where the server says who signs people in, and with which rights.
    ask: Ask,
    has_signed_in: bool,
    asked_for_more: Option<String>,
    /// The requests of the server that were not answered yet.
    replies: HashMap<RequestId, OwnedSemaphorePermit>,
    /// The room of the message that was read last.
    room: Option<SemaphorePermit<'static>>,
    /// Why the server could not be asked. The library does not pass on all of it.
    failure: Option<Failure>,
}

pub struct Asker {
    pub fetcher: Arc<Fetcher>,
    pub endpoint: Url,
    pub sign_in: Option<Arc<SignIn>>,
    /// Whose work this is, for the tasks that the library starts.
    pub context: Context,
    /// Ends all that is under way. The library waits for some of it even where nobody else does.
    pub stop: CancellationToken,
    replies: Arc<Semaphore>,
    state: Mutex<State>,
}

/// The answer to a request of the server, which makes place for another one once it is sent or
/// given up.
struct Reply<'a>(&'a Asker, RequestId);

impl Drop for Reply<'_> {
    fn drop(&mut self) {
        self.0.state().replies.remove(&self.1);
    }
}

/// What a request is about, which says what has to be looked at in its answer.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum About {
    /// Who the server is.
    Welcome,
    /// Tools whose arguments may have to be headers too.
    Tools,
    Else,
}

/// Messages that arrive one after another, as text.
enum Messages {
    Events(Box<Events>),
    Listed(std::vec::IntoIter<Value>),
}

impl Messages {
    async fn next(&mut self) -> Result<Option<Sse>, Failure> {
        let events = match self {
            Self::Events(events) => events,
            Self::Listed(messages) => {
                let message = messages.next();
                return Ok(message.map(|message| Sse::default().data(js::json_text(&message))));
            }
        };
        let event = events.next().await?;
        Ok(event.map(|event| Sse {
            id: event.id.filter(|id| !id.is_empty()),
            event: event.name,
            data: Some(match js::whole_escapes(&event.data) {
                std::borrow::Cow::Borrowed(_) => event.data,
                std::borrow::Cow::Owned(whole) => whole,
            }),
            retry: events.retry(),
        }))
    }
}

impl Asker {
    pub fn new(fetcher: Arc<Fetcher>, endpoint: Url, sign_in: Option<Arc<SignIn>>) -> Arc<Self> {
        Arc::new(Self {
            fetcher,
            endpoint,
            sign_in,
            context: Context::here(),
            stop: CancellationToken::new(),
            replies: Arc::new(Semaphore::new(REPLIES)),
            state: Mutex::default(),
        })
    }

    /// Works for whoever asks, until that ends.
    pub async fn run<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        let work = self.stop.run_until_cancelled(Box::pin(work));
        self.context.run(work).await
    }

    fn state(&self) -> MutexGuard<'_, State> {
        hold(&self.state)
    }

    /// Keeps a failure for whoever is told only that the connection closed.
    pub fn note(&self, failure: &Failure) {
        self.state().failure = Some(failure.clone());
    }

    pub fn noted(&self) -> Option<Failure> {
        self.state().failure.take()
    }

    /// Waits for the room to read a message of so many bytes. A large one before it has to be done
    /// with.
    pub async fn make_room(&self, bytes: usize) {
        let size = bytes.div_ceil(1024).min(ROOM);
        if size <= SMALL {
            return;
        }
        self.leave_room();
        if let Ok(size) = u32::try_from(size)
            && let Ok(room) = READING.acquire_many(size).await
        {
            self.state().room = Some(room);
        }
    }

    /// The answer that was read last is done with.
    pub fn leave_room(&self) {
        let room = self.state().room.take();
        if room.is_some_and(|room| room.num_permits() > LARGE) {
            return_free_memory();
        }
    }

    /// The headers of every request: who asks, in which session, and what the person gave.
    pub async fn headers(&self) -> Result<HeaderMap, Failure> {
        let mut headers = HeaderMap::new();
        if let Some(sign_in) = &self.sign_in
            && let Some(token) = sign_in.token().await
        {
            let bearer = header_value(&format!("Bearer {}", token.reveal()))?;
            headers.insert(AUTHORIZATION, bearer);
        }
        let session = self.state().session.clone();
        headers.extend(session.map(|session| (SESSION, session)));
        for (name, value) in self.fetcher.given() {
            headers.insert(name, value.clone());
        }
        Ok(headers)
    }

    pub fn keep_session(&self, answer: &Answer) {
        if let Some(session) = answer.headers.get(SESSION).filter(|it| !it.is_empty()) {
            self.state().session = Some(session.clone());
        }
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

    /// Signs in where a stream was refused for want of that, and says whether to ask again.
    pub async fn reopens(&self, answer: &Answer, had: &mut bool) -> Result<bool, Failure> {
        let Some(sign_in) = self.sign_in.as_ref().filter(|_| !*had) else {
            return Ok(false);
        };
        if answer.status != StatusCode::UNAUTHORIZED {
            return Ok(false);
        }
        self.sign_in(sign_in, true).await?;
        *had = true;
        Ok(true)
    }

    /// Takes over where a server says that people sign in.
    pub fn learn(&self, answer: &Answer) {
        let challenge = Challenge::of(answer);
        self.state().ask = Ask {
            metadata: challenge.metadata,
            scope: challenge.scope,
        };
    }

    /// Signs in where a message was refused for want of that, once for a whole connection, and
    /// says whether to send it again.
    pub async fn resends_once(&self, answer: &Answer) -> Result<bool, Failure> {
        let sign_in = self.sign_in.as_ref();
        let Some(sign_in) = sign_in.filter(|_| answer.status == StatusCode::UNAUTHORIZED) else {
            return Ok(false);
        };
        if std::mem::replace(&mut self.state().has_signed_in, true) {
            return Ok(false);
        }
        self.learn(answer);
        self.sign_in(sign_in, true).await?;
        Ok(true)
    }

    /// Signs in where a message was refused for want of that. Fails where it was refused for
    /// something else, or once more.
    pub async fn resends(&self, answer: Answer) -> Result<(), Failure> {
        let status = answer.status;
        let challenge = Challenge::of(&answer);
        let said = answer.header(WWW_AUTHENTICATE);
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
                Ok(())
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
                self.sign_in(sign_in, false).await
            }
            _ => {
                let text = text.unwrap_or_else(|_| "null".into());
                let message = format!("Error POSTing to endpoint: {text}");
                Err(http(status.as_u16(), message))
            }
        }
    }

    /// The server took a message, so the next refusal is a new one.
    pub fn taken(&self) {
        let mut state = self.state();
        state.has_signed_in = false;
        state.asked_for_more = None;
    }

    /// Makes place for another request of the server once this message is sent or given up.
    pub fn replies(&self, message: &ClientJsonRpcMessage) -> Option<impl Drop + '_> {
        let id = match message {
            ClientJsonRpcMessage::Response(response) => Some(&response.id),
            ClientJsonRpcMessage::Error(error) => error.id.as_ref(),
            _ => None,
        };
        id.map(|id| Reply(self, id.clone()))
    }

    /// Waits until the server may ask this.
    async fn admit(&self, message: &Value) {
        let id = |value: Option<&Value>| match value? {
            Value::String(id) => Some(RequestId::String(id.as_str().into())),
            id => id.as_i64().map(RequestId::Number),
        };
        match message.get("method").and_then(Value::as_str) {
            Some("notifications/cancelled") => {
                if let Some(id) = id(message.pointer("/params/requestId")) {
                    self.state().replies.remove(&id);
                }
            }
            Some(_) => {
                if let Some(id) = id(message.get("id"))
                    && let Ok(place) = self.replies.clone().acquire_owned().await
                {
                    self.state().replies.insert(id, place);
                }
            }
            None => {}
        }
    }

    /// Puts right what the library would refuse as a whole.
    pub fn mend(&self, message: &mut Value, about: About) {
        if about == About::Tools {
            self.leave_out(message);
        }
        if let Some(capabilities) = message.pointer_mut("/result/capabilities") {
            unlist(capabilities, 2);
        }
    }

    /// Leaves out the tools that ask for headers which cannot be sent.
    fn leave_out(&self, message: &mut Value) {
        let Some(Value::Array(tools)) = message.pointer_mut("/result/tools") else {
            return;
        };
        tools.retain(|tool| {
            let Some(name) = tool.get("name").and_then(Value::as_str) else {
                return true;
            };
            let can = tool.get("inputSchema").is_none_or(can_be_sent);
            if !can {
                let log = &self.fetcher.network().log;
                let fields = [("tool", name.into())];
                log.warn("mcp.tool.header_annotation_invalid", &fields);
            }
            can
        });
    }

    fn stream(
        self: &Arc<Self>,
        messages: Messages,
        about: About,
    ) -> BoxStream<'static, Result<Sse, Error>> {
        let asker = self.clone();
        let next = async move |mut messages: Messages| {
            let next = asker.run(messages.next()).await;
            let next = next.unwrap_or(Ok(None));
            let next = next.map_err(|failure| Error::Body(Box::new(failure)))?;
            let Some(mut message) = next else {
                return Ok(None);
            };
            let text = message.data.as_deref().unwrap_or_default();
            asker.make_room(text.len()).await;
            if has_to_be_seen(text)
                && let Ok(mut read) = serde_json::from_str(text)
            {
                asker.admit(&read).await;
                let mend = async { asker.mend(&mut read, about) };
                asker.context.run(mend).await;
                message.data = Some(js::json_text(&read));
                if read.get("method").is_some() {
                    // Nobody says when these are done with, which is soon.
                    asker.leave_room();
                }
            }
            if about == About::Welcome && !is_message(&message) {
                // The library would take it for the welcome, and give up.
                message.data = None;
            }
            Ok(Some((message, messages)))
        };
        let next = Arc::new(next);
        stream::try_unfold(messages, move |messages| {
            let next = next.clone();
            async move { next(messages).await }
        })
        .boxed()
    }

    /// The messages of a stream.
    pub fn events(
        self: &Arc<Self>,
        body: Reader,
        about: About,
    ) -> BoxStream<'static, Result<Sse, Error>> {
        self.stream(Messages::Events(Box::new(Events::new(body))), about)
    }

    /// The same, for messages that came all at once.
    pub fn listed(
        self: &Arc<Self>,
        messages: Vec<Value>,
        about: About,
    ) -> BoxStream<'static, Result<Sse, Error>> {
        self.stream(Messages::Listed(messages.into_iter()), about)
    }
}

/// Makes objects of the lists down to a depth: PHP writes an object without fields as one.
fn unlist(value: &mut Value, depth: usize) {
    match value {
        Value::Array(_) => *value = Value::Object(Map::new()),
        Value::Object(fields) if depth > 0 => {
            fields.values_mut().for_each(|it| unlist(it, depth - 1));
        }
        _ => {}
    }
}

/// Whether a message may be the server's own, or need mending. Most of what comes is one large
/// answer, which need not be read twice.
pub fn has_to_be_seen(message: &str) -> bool {
    let has = |word| message.contains(word);
    has("\"method\"") || has("\"capabilities\"") || has("x-mcp-header")
}

/// Whether an event is a message of the protocol, and not a sign of life.
fn is_message(event: &Sse) -> bool {
    let is_named = |name: &str| name.is_empty() || name == "message";
    let text = event.data.as_deref().unwrap_or_default();
    event.event.as_deref().is_none_or(is_named)
        && serde_json::from_str::<ServerJsonRpcMessage>(text).is_ok()
}

/// The headers of a message that is JSON.
pub fn with_json(mut headers: HeaderMap) -> HeaderMap {
    headers.insert(CONTENT_TYPE, JSON);
    headers
}
