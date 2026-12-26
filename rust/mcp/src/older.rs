//! The older way of reaching a tool server: one stream for all it says, and another address to
//! ask at. `rmcp`, the official library, no longer has it, so this is its transport for that.
//! Mirrors `client/sse.js` of `@modelcontextprotocol/sdk` 1.32.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use http::StatusCode;
use http::header::{ACCEPT, CONTENT_TYPE, HeaderValue, WWW_AUTHENTICATE};
use rakazo_core::failure::{Failure, Kind};
use rakazo_core::js;
use rakazo_core::locks::hold;
use rmcp::RoleClient;
use rmcp::model::{ClientJsonRpcMessage, ServerJsonRpcMessage, ServerResult};
use rmcp::transport::Transport;
use sse_stream::{Error, Sse};
use tokio::sync::{mpsc, oneshot};
use tokio::time::sleep;
use url::Url;

use crate::answer::{EVENTS, Reader};
use crate::asker::{About, Asker, with_json};
use crate::failure::{SSE, closed, wrong_address};
use crate::remote::Asked;

const VERSION: &str = "mcp-protocol-version";
/// How many messages wait to be read before the server has to.
const WAITING: usize = 16;
/// How long to wait before the stream is opened again, where the server does not say.
const REOPENS: Duration = Duration::from_secs(3);

/// What the server said of how to ask it.
#[derive(Default)]
struct Known {
    address: Option<Url>,
    version: Option<HeaderValue>,
}

/// Why the stream did not open, and whether it is tried again.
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

/// The version of the protocol that a server chose with this message.
fn version(message: &ServerJsonRpcMessage) -> Option<HeaderValue> {
    let ServerJsonRpcMessage::Response(response) = message else {
        return None;
    };
    let ServerResult::InitializeResult(welcome) = &response.result else {
        return None;
    };
    HeaderValue::from_str(welcome.protocol_version.as_str()).ok()
}

/// Reads the stream for as long as the connection is open.
struct Listener {
    asker: Arc<Asker>,
    known: Arc<Mutex<Known>>,
    messages: mpsc::Sender<ServerJsonRpcMessage>,
    /// Told once whether the server said where to ask.
    ready: Option<oneshot::Sender<Result<(), Failure>>>,
    wait: Duration,
}

impl Listener {
    async fn open(&self) -> Result<Reader, Unopened> {
        let asker = &self.asker;
        let mut has_signed_in = false;
        let over = |failure| Unopened {
            failure,
            is_over: true,
        };
        loop {
            let answer = match asker.headers().await {
                Ok(mut headers) => {
                    headers.insert(ACCEPT, HeaderValue::from_static(EVENTS));
                    let asked = Asked {
                        headers,
                        ..Asked::get(asker.endpoint.clone())
                    };
                    asker.fetcher.send(asked).await
                }
                Err(failure) => Err(failure),
            };
            let answer = answer.map_err(|failure| Unopened {
                failure: of_events(None, &flat(&failure)).caused_by(failure),
                is_over: false,
            })?;
            if answer.status == StatusCode::UNAUTHORIZED
                && answer.header(WWW_AUTHENTICATE).is_some()
                && asker.sign_in.is_some()
                && !has_signed_in
            {
                asker.learn(&answer);
            }
            let reopens = asker.reopens(&answer, &mut has_signed_in).await;
            if reopens.map_err(over)? {
                continue;
            }
            let status = answer.status.as_u16();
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
        let endpoint = &self.asker.endpoint;
        let address = endpoint.join(given).map_err(|_| wrong_address())?;
        if address.origin() != endpoint.origin() {
            let origin = address.origin().ascii_serialization();
            return Err(Failure::new(format!(
                "Endpoint origin does not match connection origin: {origin}"
            )));
        }
        hold(&self.known).address = Some(address);
        Ok(())
    }

    fn tell(&mut self, whether: Result<(), Failure>) {
        if let Some(ready) = self.ready.take() {
            // Nobody waits any longer when this fails.
            let _ = ready.send(whether);
        }
    }

    /// Takes an event, and says whether the connection goes on.
    async fn take(&mut self, event: Sse) -> bool {
        let data = event.data.unwrap_or_default();
        match event.event.as_deref() {
            Some("endpoint") => {
                let learned = self.learn_address(&data);
                let is_right = learned.is_ok();
                self.tell(learned);
                is_right
            }
            None | Some("message") => match serde_json::from_str(&data) {
                Ok(message) => {
                    if let Some(version) = version(&message) {
                        hold(&self.known).version = Some(version);
                    }
                    self.messages.send(message).await.is_ok()
                }
                // What cannot be read answers nothing, and the request goes on waiting.
                Err(_) => true,
            },
            Some(_) => true,
        }
    }

    async fn listen(mut self) {
        loop {
            let failure = match self.open().await {
                Ok(body) => {
                    let mut events = self.asker.events(body, About::Else);
                    while let Some(Ok::<Sse, Error>(event)) = events.next().await {
                        self.wait = event.retry.map_or(self.wait, Duration::from_millis);
                        if !self.take(event).await {
                            return;
                        }
                    }
                    of_events(None, "undefined")
                }
                Err(unopened) if unopened.is_over && self.ready.is_none() => {
                    // What was asked before may still be answered by nobody, until its time is up.
                    return self.messages.closed().await;
                }
                Err(unopened) => unopened.failure,
            };
            if self.ready.is_some() {
                return self.tell(Err(failure));
            }
            sleep(self.wait).await;
        }
    }
}

pub struct Older {
    asker: Arc<Asker>,
    known: Arc<Mutex<Known>>,
    messages: mpsc::Receiver<ServerJsonRpcMessage>,
}

impl Older {
    /// Opens the stream, and waits until the server says where to ask.
    pub async fn open(asker: Arc<Asker>) -> Result<Self, Failure> {
        let (ready, is_ready) = oneshot::channel();
        let (sender, messages) = mpsc::channel(WAITING);
        let known = Arc::<Mutex<Known>>::default();
        let listener = Listener {
            asker: asker.clone(),
            known: known.clone(),
            messages: sender,
            ready: Some(ready),
            wait: REOPENS,
        };
        let listening = asker.clone();
        tokio::spawn(async move { listening.run(listener.listen()).await });
        is_ready.await.map_err(|_| closed())??;
        Ok(Self {
            asker,
            known,
            messages,
        })
    }
}

async fn post(
    asker: &Asker,
    known: &Mutex<Known>,
    message: &ClientJsonRpcMessage,
) -> Result<(), Failure> {
    let _reply = asker.replies(message);
    let body = js::json_text(message);
    loop {
        let mut headers = with_json(asker.headers().await?);
        let to = {
            let known = hold(known);
            if let Some(version) = known
                .version
                .clone()
                .filter(|_| !headers.contains_key(VERSION))
            {
                headers.insert(VERSION, version);
            }
            known.address.clone()
        };
        let to = to.ok_or_else(|| Failure::new("Not connected"))?;
        let asked = Asked::post(to, headers, body.clone());
        let answer = asker.fetcher.send(asked).await?;
        if answer.is_ok() {
            return Ok(());
        }
        if asker.resends_once(&answer).await? {
            continue;
        }
        let status = answer.status.as_u16();
        let text = answer.body.text().await.unwrap_or_else(|_| "null".into());
        return Err(Failure::new(format!(
            "Error POSTing to endpoint (HTTP {status}): {text}"
        )));
    }
}

impl Transport<RoleClient> for Older {
    type Error = Failure;

    fn send(
        &mut self,
        message: ClientJsonRpcMessage,
    ) -> impl Future<Output = Result<(), Failure>> + Send + 'static {
        let (asker, known) = (self.asker.clone(), self.known.clone());
        async move {
            let posted = asker.run(post(&asker, &known, &message)).await;
            let posted = posted.unwrap_or_else(|| Err(closed()));
            posted.inspect_err(|failure| asker.note(failure))
        }
    }

    async fn receive(&mut self) -> Option<ServerJsonRpcMessage> {
        self.messages.recv().await
    }

    async fn close(&mut self) -> Result<(), Failure> {
        self.asker.stop.cancel();
        Ok(())
    }
}
