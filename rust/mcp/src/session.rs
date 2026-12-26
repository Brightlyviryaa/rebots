//! A session with a tool server. Mirrors `McpSession` in
//! `packages/adapters/src/mcp/mcp-transport.ts`. Dropping it closes everything it opened.

use std::sync::Arc;
use std::time::Duration;

use http::{HeaderMap, HeaderName, HeaderValue, Method};
use rakazo_core::failure::Failure;
use rmcp::model::{
    ClientRequest, ErrorData, ListToolsRequest, PaginatedRequestParams, ProtocolVersion,
};
use rmcp::service::{
    ClientInitializeError, PeerRequestOptions, RoleClient, RunningService, ServiceError,
    serve_client,
};
use rmcp::transport::DynamicTransportError;
use rmcp::transport::streamable_http_client::StreamableHttpError;
use serde_json::Value;
use tokio::time::{Instant, timeout, timeout_at};
use tokio_util::sync::DropGuard;
use url::Url;

use crate::address::{Allowed, valid};
use crate::asker::{Asker, SESSION};
use crate::failure::{SSE, closed, protocol};
use crate::fetcher::{Fetcher, Options, Sends};
use crate::host::Host;
use crate::message::invalid;
use crate::network::Network;
use crate::oauth::sign_in::SignIn;
use crate::older::Older;
use crate::remote::{Asked, Remote, Waits};
use crate::request_mode::discover;
use crate::streamable::Streamable;
use crate::tools::{Limits, Tool, page};

/// The protocol's versions this side speaks, newest first.
const VERSIONS: [&str; 5] = [
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
    "2024-10-07",
];
/// How long an answer may take where nothing else is said.
const ANSWER: Duration = Duration::from_secs(60);
/// Past every wait that decides when a call ends, so that it only catches a connection that
/// nobody closes.
const WAITS: Waits = Waits(Duration::from_secs(31 * 60));
/// How long a server may take to hear that an answer is no longer wanted.
const CANCELS: Duration = Duration::from_secs(5);
/// How long it may take to hear that a session is.
const ENDS: Duration = Duration::from_secs(2);
const VERSION_HEADER: HeaderName = HeaderName::from_static("mcp-protocol-version");
/// The protocol's code for an answer that did not come in time.
const LATE: i64 = -32001;

/// The two ways that a server can be reached.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    Streamable,
    /// The older one: a stream of events, and another address to ask at.
    Events,
}

pub struct Session {
    service: RunningService<RoleClient, Host>,
    asker: Arc<Asker>,
    version: &'static str,
    /// Whether each request says all about itself, because the server keeps no sessions.
    is_single: bool,
    /// What the server calls itself.
    pub peer: String,
    _stops: DropGuard,
}

type Opened = Result<Session, Failure>;

/// Where a server is and how to ask it.
pub struct Server<'a> {
    pub url: &'a str,
    pub transport: Transport,
    pub headers: &'a [(String, String)],
    pub sign_in: Option<Arc<SignIn>>,
    /// Whether the person's headers may go to this machine without encryption.
    pub local_credentials: bool,
}

/// Who asks.
#[derive(Clone, Copy)]
pub struct Client<'a> {
    pub name: &'a str,
    /// Whether the server may ask the person something.
    pub asks: bool,
}

/// Why the connection ended, as far as it is known.
fn ended(asker: &Asker) -> Failure {
    let noted = asker.noted();
    noted.unwrap_or_else(closed)
}

/// The time for all of a connection is up.
fn late() -> Failure {
    protocol(
        LATE,
        "TimeoutError: The operation was aborted due to timeout",
    )
}

/// Why the library could not begin a session.
fn unbegun(error: ClientInitializeError, asker: &Asker) -> Failure {
    match error {
        ClientInitializeError::TransportError { error, .. } => {
            unsent(error).unwrap_or_else(|| ended(asker))
        }
        ClientInitializeError::JsonRpcError(error) => refused(&error),
        ClientInitializeError::ExpectedInitResult(_) => {
            invalid("result", "expected what a server says of itself")
        }
        _ => ended(asker),
    }
}

/// Why a message did not reach the server. Nothing where the connection closed before.
fn unsent(error: DynamicTransportError) -> Option<Failure> {
    match error.error.downcast::<StreamableHttpError<Failure>>() {
        Ok(error) => match *error {
            StreamableHttpError::Client(failure) => Some(failure),
            StreamableHttpError::TransportChannelClosed => None,
            error => Some(Failure::new(error.to_string())),
        },
        Err(error) => error.downcast::<Failure>().ok().map(|failure| *failure),
    }
}

fn refused(error: &ErrorData) -> Failure {
    protocol(error.code.0.into(), &error.message)
}

impl Session {
    async fn open(asker: Arc<Asker>, host: Host, kind: Transport, until: Instant) -> Opened {
        let mut session = Self::begin(asker, host, kind, until).await?;
        if kind == Transport::Streamable {
            let host = session.service.service();
            let discovered = discover(&session.asker, host, until, session.version);
            session.is_single = discovered.await;
        }
        Ok(session)
    }

    /// Only makes a server's acquaintance, to see whether it wants a sign-in.
    pub(crate) async fn greet(
        fetcher: Arc<Fetcher>,
        sign_in: Arc<SignIn>,
        limit: Duration,
    ) -> Opened {
        let host = Host::new("rakazo-oauth", false, fetcher.network().log.clone());
        let url = fetcher.resource().clone();
        let asker = Asker::new(fetcher, url, Some(sign_in));
        Self::begin(asker, host, Transport::Streamable, Instant::now() + limit).await
    }

    async fn begin(asker: Arc<Asker>, host: Host, kind: Transport, until: Instant) -> Opened {
        let stops = asker.stop.clone().drop_guard();
        let begun = async {
            let service = match kind {
                Transport::Streamable => {
                    let transport = Streamable::transport(asker.clone());
                    Box::pin(serve_client(host, transport)).await
                }
                Transport::Events => {
                    let transport = Older::open(asker.clone()).await?;
                    Box::pin(serve_client(host, transport)).await
                }
            };
            service.map_err(|error| unbegun(error, &asker))
        };
        let begun = timeout_at(until, begun).await;
        let service = begun.unwrap_or_else(|_| Err(late()))?;
        asker.leave_room();
        let welcome = service.peer_info();
        let welcome = welcome.ok_or_else(|| ended(&asker))?;
        let spoken = welcome.protocol_version.as_str();
        let version = VERSIONS.into_iter().find(|known| *known == spoken);
        let version = version.ok_or_else(|| {
            let message = "Server's protocol version is not supported";
            Failure::new(format!("{message}: {spoken}"))
        })?;
        let peer = welcome.server_info.as_ref().map(|info| info.name.clone());
        Ok(Self {
            service,
            asker,
            version,
            peer: peer.unwrap_or_default(),
            is_single: false,
            _stops: stops,
        })
    }

    pub async fn connect(
        server: Server<'_>,
        client: Client<'_>,
        network: Network,
        limit: Duration,
    ) -> Result<Self, Failure> {
        let allows = Allowed::new(network.allow_private);
        let url = valid(
            server.url,
            Allowed {
                local_http: true,
                ..allows
            },
        )?;
        let options = Options {
            waits: WAITS,
            local_credentials: server.local_credentials,
            falls_back: true,
            notes_challenges: server.sign_in.is_some(),
            ..Options::default()
        };
        let fetcher = Fetcher::new(url.clone(), server.headers, network, options)?;
        let fetcher = Arc::new(fetcher);
        let host = Host::new(client.name, client.asks, fetcher.network().log.clone());
        let until = Instant::now() + limit;
        let open = |kind| {
            let asker = Asker::new(fetcher.clone(), url.clone(), server.sign_in.clone());
            Self::open(asker, host.clone(), kind, until)
        };
        match open(server.transport).await {
            // An address that was saved for the older way may speak the newer one by now.
            Err(failure) if failure.is(SSE) && failure.status == Some(405) => {
                open(Transport::Streamable).await
            }
            opened => opened,
        }
    }

    /// Connects to a server that nobody signs in to, whose address was looked at already.
    pub async fn of_source(
        url: Url,
        headers: HeaderMap,
        network: Network,
        until: Instant,
    ) -> Result<Self, Failure> {
        let remote = Remote::new(network.clone(), WAITS);
        let fetcher = Fetcher::over(Box::new(remote), url.clone(), &headers, network);
        let host = Host::new("rakazo", false, fetcher.network().log.clone());
        let asker = Asker::new(fetcher.into(), url, None);
        Self::open(asker, host, Transport::Streamable, until).await
    }

    /// Connects to a server of the older kind, that keeps sessions, in a way of the caller's own.
    /// End it with [`Self::end`].
    pub async fn over(
        sends: Box<dyn Sends>,
        url: Url,
        headers: &HeaderMap,
        network: Network,
        until: Instant,
    ) -> Result<Self, Failure> {
        let fetcher = Fetcher::over(sends, url.clone(), headers, network);
        let host = Host::new("rakazo", false, fetcher.network().log.clone());
        let asker = Asker::new(fetcher.into(), url, None);
        Self::begin(asker, host, Transport::Streamable, until).await
    }

    /// Has the server forget the session, which it need not wait to expire.
    pub async fn end(self) {
        let asked = async {
            let mut headers = self.asker.headers().await.ok()?;
            headers.get(SESSION)?;
            let version = HeaderValue::from_static(self.version);
            headers.insert(VERSION_HEADER, version);
            let asked = Asked {
                method: Method::DELETE,
                url: self.asker.endpoint.clone(),
                headers,
                body: None,
            };
            self.asker.fetcher.send(asked).await.ok()
        };
        // It ends either way.
        let _ = timeout(ENDS, asked).await;
    }

    /// The names of the first page of tools, also of those that are not for models.
    pub async fn tool_names(&self, until: Instant) -> Result<Vec<String>, Failure> {
        let listed = self.page(None, until, late).await;
        let log = &self.asker.fetcher.network().log;
        let read = listed.and_then(|listed| page(&listed, log));
        self.asker.leave_room();
        Ok(read?.0.into_iter().map(|tool| tool.name).collect())
    }

    /// The tools that models may use, up to the limits.
    pub async fn tools(&self, limits: Limits) -> Result<Vec<Tool>, Failure> {
        let late = || protocol(LATE, "Request timed out");
        self.listed(limits, || Instant::now() + ANSWER, late).await
    }

    /// The same, all of them by a time.
    pub async fn tools_until(&self, limits: Limits, until: Instant) -> Result<Vec<Tool>, Failure> {
        self.listed(limits, || until, late).await
    }

    async fn listed(
        &self,
        limits: Limits,
        until: impl Fn() -> Instant,
        late: fn() -> Failure,
    ) -> Result<Vec<Tool>, Failure> {
        let mut tools: Vec<Tool> = Vec::new();
        let mut next: Option<String> = None;
        for _ in 0..limits.pages {
            let listed = self.page(next, until(), late).await;
            let log = &self.asker.fetcher.network().log;
            let read = listed.and_then(|listed| page(&listed, log));
            self.asker.leave_room();
            let (more, cursor) = read?;
            let more = more.into_iter().filter(|tool| tool.is_for_models);
            tools.extend(more.take(limits.tools - tools.len()));
            next = cursor;
            if next.is_none() || tools.len() >= limits.tools {
                break;
            }
        }
        Ok(tools)
    }

    async fn page(
        &self,
        cursor: Option<String>,
        until: Instant,
        late: fn() -> Failure,
    ) -> Result<Value, Failure> {
        let request = ListToolsRequest {
            params: cursor
                .map(|cursor| PaginatedRequestParams::default().with_cursor(Some(cursor))),
            ..ListToolsRequest::default()
        };
        let host = self.service.service();
        let mut options = PeerRequestOptions::no_options();
        options.meta = match self.is_single {
            true => Some(host.about(ProtocolVersion::V_2026_07_28)),
            false => host.about_asking(),
        };
        let peer = self.service.peer();
        let asked =
            peer.send_request_with_option(ClientRequest::ListToolsRequest(request), options);
        let mut asked = asked.await.map_err(|error| self.failed(error))?;
        let Ok(answer) = timeout_at(until, &mut asked.rx).await else {
            // The server may be as slow to take this as it was to answer.
            tokio::spawn(timeout(CANCELS, asked.cancel(Some(late().message))));
            return Err(late());
        };
        let answer = answer.unwrap_or(Err(ServiceError::TransportClosed));
        let answer = answer.map_err(|error| self.failed(error))?;
        // Read again, more strictly than the library does.
        serde_json::to_value(answer).map_err(Failure::from)
    }

    fn failed(&self, error: ServiceError) -> Failure {
        match error {
            ServiceError::McpError(error) => refused(&error),
            ServiceError::TransportSend(error) => {
                unsent(error).unwrap_or_else(|| ended(&self.asker))
            }
            _ => ended(&self.asker),
        }
    }
}
