//! Asks a tool server for `rmcp`, the official library, which keeps the session: over the
//! network of [`Fetcher`](crate::fetcher::Fetcher), in the name of whoever signed in.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::stream::BoxStream;
use http::StatusCode;
use http::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use rakazo_core::failure::Failure;
use rakazo_core::js;
use rmcp::model::{ClientJsonRpcMessage, ClientRequest, ServerJsonRpcMessage};
use rmcp::transport::common::client_side_sse::SseRetryPolicy;
use rmcp::transport::streamable_http_client::{
    StreamableHttpClient, StreamableHttpClientTransport, StreamableHttpClientTransportConfig,
    StreamableHttpError, StreamableHttpPostResponse,
};
use serde_json::Value;
use sse_stream::{Error, Sse};

use crate::answer::{Answer, EVENTS};
use crate::asker::{About, Asker, has_to_be_seen, with_json};
use crate::failure::{closed, http, not_http};
use crate::message::{self, invalid};
use crate::remote::{Asked, header_value};

const LAST_EVENT: HeaderName = HeaderName::from_static("last-event-id");
const METHOD: HeaderName = HeaderName::from_static("mcp-method");
const BOTH: HeaderValue = HeaderValue::from_static("application/json, text/event-stream");

type Headers = HashMap<HeaderName, HeaderValue>;
type Refused = StreamableHttpError<Failure>;

/// How often a stream that ended early is opened again, and when.
#[derive(Debug)]
struct Reopens;

impl SseRetryPolicy for Reopens {
    fn retry(&self, before: usize) -> Option<Duration> {
        [1000, 1500].get(before).copied().map(Duration::from_millis)
    }
}

#[derive(Clone)]
pub struct Streamable(Arc<Asker>);

impl Streamable {
    pub fn transport(asker: Arc<Asker>) -> StreamableHttpClientTransport<Self> {
        let mut config = StreamableHttpClientTransportConfig::with_uri(asker.endpoint.as_str())
            // A new session would not know what the old one was told.
            .reinit_on_expired_session(false);
        config.retry_config = Arc::new(Reopens);
        StreamableHttpClientTransport::with_client(Self(asker), config)
    }

    /// The headers of a request. One that is complete in itself is part of no session, and what
    /// it says of itself goes before what the person gave.
    async fn headers(&self, more: &Headers) -> Result<HeaderMap, Failure> {
        let mut headers = self.0.headers().await?;
        let is_single = more.contains_key(&METHOD);
        if is_single {
            for name in ["mcp-session-id", "mcp-name"] {
                headers.remove(name);
            }
        }
        for (name, value) in more {
            if is_single || !headers.contains_key(name) {
                headers.insert(name, value.clone());
            }
        }
        Ok(headers)
    }

    async fn post(
        &self,
        message: &ClientJsonRpcMessage,
        more: &Headers,
    ) -> Result<StreamableHttpPostResponse, Failure> {
        let asker = &self.0;
        let _reply = asker.replies(message);
        let body = js::json_text(message);
        let answer = loop {
            let mut headers = with_json(self.headers(more).await?);
            headers.insert(ACCEPT, BOTH);
            let asked = Asked::post(asker.endpoint.clone(), headers, body.clone());
            let answer = asker.fetcher.send(asked).await?;
            asker.keep_session(&answer);
            if answer.is_ok() {
                break answer;
            }
            asker.resends(answer).await?;
        };
        asker.taken();
        let ClientJsonRpcMessage::Request(request) = message else {
            return Ok(StreamableHttpPostResponse::Accepted);
        };
        if answer.status == StatusCode::ACCEPTED {
            return Ok(StreamableHttpPostResponse::Accepted);
        }
        let about = match &request.request {
            ClientRequest::InitializeRequest(_) => About::Welcome,
            ClientRequest::ListToolsRequest(_) if more.contains_key(&METHOD) => About::Tools,
            _ => About::Else,
        };
        self.read(answer, about).await
    }

    async fn read(
        &self,
        answer: Answer,
        about: About,
    ) -> Result<StreamableHttpPostResponse, Failure> {
        let asker = &self.0;
        let session = answer.header("mcp-session-id").filter(|it| !it.is_empty());
        match answer.media_type().as_deref() {
            Some(EVENTS) => {
                let events = asker.events(answer.body, about);
                Ok(StreamableHttpPostResponse::Sse(events, session))
            }
            Some("application/json") => {
                let text = answer.body.text().await?;
                asker.make_room(text.len()).await;
                if !has_to_be_seen(&text)
                    && let Ok(message) = serde_json::from_str(&js::whole_escapes(&text))
                {
                    return Ok(StreamableHttpPostResponse::Json(message, session));
                }
                let read = message::json(&text)?;
                drop(text);
                let mut message = match read {
                    Value::Array(messages) => {
                        let messages = asker.listed(messages, about);
                        return Ok(StreamableHttpPostResponse::Sse(messages, session));
                    }
                    message => message,
                };
                asker.mend(&mut message, about);
                let message: ServerJsonRpcMessage = serde_json::from_value(message)
                    .map_err(|error| invalid("message", &error.to_string()))?;
                Ok(StreamableHttpPostResponse::Json(message, session))
            }
            _ => {
                let kind = answer.header(CONTENT_TYPE);
                let kind = kind.unwrap_or_else(|| "null".into());
                Err(not_http(format!("Unexpected content type: {kind}")))
            }
        }
    }

    /// Opens the stream for what the server says of its own accord. It need not have one.
    async fn open(
        &self,
        mut last: Option<String>,
        more: &Headers,
    ) -> Result<BoxStream<'static, Result<Sse, Error>>, Refused> {
        let asker = &self.0;
        let mut has_signed_in = false;
        loop {
            let mut headers = self.headers(more).await.map_err(Refused::Client)?;
            headers.insert(ACCEPT, HeaderValue::from_static(EVENTS));
            if let Some(last) = &last {
                let last = header_value(last).map_err(Refused::Client)?;
                headers.insert(LAST_EVENT, last);
            }
            let asked = Asked {
                headers,
                ..Asked::get(asker.endpoint.clone())
            };
            let answer = asker.fetcher.send(asked).await.map_err(Refused::Client)?;
            let reopens = asker.reopens(&answer, &mut has_signed_in).await;
            if reopens.map_err(Refused::Client)? {
                last = None;
                continue;
            }
            return match answer.status {
                StatusCode::NO_CONTENT
                | StatusCode::RESET_CONTENT
                | StatusCode::METHOD_NOT_ALLOWED => Err(Refused::ServerDoesNotSupportSse),
                StatusCode::NOT_FOUND => Err(Refused::SessionExpired),
                _ if answer.is_ok() => Ok(asker.events(answer.body, About::Else)),
                status => {
                    let reason = status.canonical_reason().unwrap_or_default();
                    let message = format!("Failed to open SSE stream: {reason}");
                    Err(Refused::Client(http(status.as_u16(), message)))
                }
            };
        }
    }
}

impl StreamableHttpClient for Streamable {
    type Error = Failure;

    async fn post_message(
        &self,
        _address: Arc<str>,
        message: ClientJsonRpcMessage,
        _session: Option<Arc<str>>,
        _token: Option<String>,
        more: Headers,
    ) -> Result<StreamableHttpPostResponse, Refused> {
        let posted = self.0.run(self.post(&message, &more)).await;
        let posted = posted.unwrap_or_else(|| Err(closed()));
        posted.map_err(|failure| {
            self.0.note(&failure);
            Refused::Client(failure)
        })
    }

    /// The servers let sessions end by themselves.
    async fn delete_session(
        &self,
        _address: Arc<str>,
        _session: Arc<str>,
        _token: Option<String>,
        _more: Headers,
    ) -> Result<(), Refused> {
        Ok(())
    }

    async fn get_stream(
        &self,
        _address: Arc<str>,
        _session: Option<Arc<str>>,
        last: Option<String>,
        _token: Option<String>,
        more: Headers,
    ) -> Result<BoxStream<'static, Result<Sse, Error>>, Refused> {
        let opened = self.0.run(self.open(last, &more)).await;
        opened.unwrap_or_else(|| Err(Refused::Client(closed())))
    }
}
