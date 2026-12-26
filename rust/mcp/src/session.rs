//! A session with a tool server. Mirrors `McpSession` in
//! `packages/adapters/src/mcp/mcp-transport.ts`. Dropping it closes everything it opened.

use std::sync::Arc;
use std::time::Duration;

use http::HeaderMap;
use rakazo_core::failure::Failure;
use serde_json::{Map, Value};
use tokio::time::Instant;
use tokio_util::sync::DropGuard;
use url::Url;

use crate::address::{Allowed, valid};
use crate::failure::SSE;
use crate::fetcher::{Fetcher, Options};
use crate::message::{Fields, invalid};
use crate::network::Network;
use crate::oauth::sign_in::SignIn;
use crate::remote::Waits;
use crate::request_mode::{Decoration, discover};
use crate::tools::{Limits, Tool, check_server, page};
use crate::wire::{Late, Transport, Wire};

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

pub struct Session {
    wire: Arc<Wire>,
    /// What the server calls itself.
    pub peer: String,
    _closes: DropGuard,
}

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

/// The version of the protocol to speak, and what the server calls itself.
fn check_welcome(result: &Map<String, Value>) -> Result<(&'static str, String), Failure> {
    let result = Fields {
        of: result,
        place: "result".into(),
    };
    result.about()?;
    let version = result.text("protocolVersion")?;
    let can = result.within("capabilities")?;
    let can = can.ok_or_else(|| invalid(&result.at("capabilities"), "expected object"))?;
    can.objects(&["logging", "completions"])?;
    for name in ["experimental", "extensions"] {
        if let Some(more) = can.within(name)? {
            let names: Vec<&str> = more.of.keys().map(String::as_str).collect();
            more.objects(&names)?;
        }
    }
    for name in ["prompts", "resources", "tools"] {
        if let Some(more) = can.within(name)? {
            more.flags(&["listChanged"])?;
        }
    }
    if let Some(resources) = can.within("resources")? {
        resources.flags(&["subscribe"])?;
    }
    if let Some(tasks) = can.within("tasks")? {
        tasks.objects(&["list", "cancel"])?;
        let requests = tasks.within("requests")?;
        let of_tools = requests.map(|requests| requests.within("tools"));
        if let Some(of_tools) = of_tools.transpose()?.flatten() {
            of_tools.objects(&["call"])?;
        }
    }
    let server = result.within("serverInfo")?;
    let server = server.ok_or_else(|| invalid(&result.at("serverInfo"), "expected object"))?;
    check_server(&server)?;
    result.texts(&["instructions"])?;
    let known = VERSIONS.into_iter().find(|known| *known == version);
    let known = known.ok_or_else(|| {
        let message = "Server's protocol version is not supported";
        Failure::new(format!("{message}: {version}"))
    })?;
    Ok((known, server.text("name")?.to_owned()))
}

impl Session {
    async fn open(wire: Arc<Wire>, until: Instant) -> Result<Self, Failure> {
        let (session, version) = Self::begin(wire, until).await?;
        if session.wire.kind() == Transport::Streamable {
            discover(&session.wire, until, version).await;
        }
        Ok(session)
    }

    /// Only makes a server's acquaintance, to see whether it wants a sign-in.
    pub(crate) async fn greet(
        fetcher: Arc<Fetcher>,
        sign_in: Arc<SignIn>,
        limit: Duration,
    ) -> Result<Self, Failure> {
        let url = fetcher.resource().clone();
        let who = Decoration::new("rakazo-oauth", false);
        let wire = Wire::new(fetcher, url, Transport::Streamable, who, Some(sign_in));
        let (session, _) = Self::begin(wire, Instant::now() + limit).await?;
        Ok(session)
    }

    async fn begin(wire: Arc<Wire>, until: Instant) -> Result<(Self, &'static str), Failure> {
        let mut session = Self {
            _closes: wire.stop().drop_guard(),
            wire,
            peer: String::new(),
        };
        let wire = &session.wire;
        if wire.kind() == Transport::Events {
            wire.start().await?;
        }
        let who = &wire.decoration;
        let params = Map::from_iter([
            ("protocolVersion".into(), VERSIONS[0].into()),
            ("capabilities".into(), who.capabilities().clone()),
            ("clientInfo".into(), who.info().clone()),
        ]);
        let welcome = wire.request("initialize", Some(params), until, Late::Connection);
        let (version, peer) = check_welcome(&welcome.await?)?;
        wire.speaks(version);
        wire.notify("notifications/initialized", until).await?;
        session.peer = peer;
        Ok((session, version))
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
        let decoration = Decoration::new(client.name, client.asks);
        let until = Instant::now() + limit;
        let wire = |kind| {
            Wire::new(
                fetcher.clone(),
                url.clone(),
                kind,
                decoration.clone(),
                server.sign_in.clone(),
            )
        };
        match Self::open(wire(server.transport), until).await {
            // An address that was saved for the older way may speak the newer one by now.
            Err(failure) if failure.is(SSE) && failure.status == Some(405) => {
                Self::open(wire(Transport::Streamable), until).await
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
        let options = Options {
            waits: WAITS,
            plain: true,
            ..Options::default()
        };
        let headers = headers.iter();
        let headers = headers.map(|(name, value)| (name.clone(), value.clone()));
        let fetcher = Fetcher::of(url.clone(), headers.collect(), network, options);
        let who = Decoration::new("rakazo", false);
        let wire = Wire::new(fetcher.into(), url, Transport::Streamable, who, None);
        Self::open(wire, until).await
    }

    /// The tools that models may use, up to the limits.
    pub async fn tools(&self, limits: Limits) -> Result<Vec<Tool>, Failure> {
        self.listed(limits, || (Instant::now() + ANSWER, Late::Answer))
            .await
    }

    /// The same, all of them by a time.
    pub async fn tools_until(&self, limits: Limits, until: Instant) -> Result<Vec<Tool>, Failure> {
        self.listed(limits, || (until, Late::Connection)).await
    }

    async fn listed(
        &self,
        limits: Limits,
        end: impl Fn() -> (Instant, Late),
    ) -> Result<Vec<Tool>, Failure> {
        let mut tools: Vec<Tool> = Vec::new();
        let mut next: Option<String> = None;
        for _ in 0..limits.pages {
            let mut params = Map::new();
            params.extend(next.map(|next| ("cursor".to_owned(), next.into())));
            let about = self.wire.decoration.about_asking();
            params.extend(about.map(|about| ("_meta".to_owned(), about)));
            let params = Some(params).filter(|params| !params.is_empty());
            let (until, late) = end();
            let listed = self.wire.request("tools/list", params, until, late);
            let log = &self.wire.fetcher.network().log;
            let (more, cursor) = page(&listed.await?, log)?;
            tools.extend(more.into_iter().take(limits.tools - tools.len()));
            next = cursor;
            if next.is_none() || tools.len() >= limits.tools {
                break;
            }
        }
        Ok(tools)
    }
}
