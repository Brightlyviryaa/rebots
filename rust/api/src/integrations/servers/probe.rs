//! Asks a tool server whether it answers and what it can do. Mirrors `probe` in
//! `packages/adapters/src/mcp/mcp-connector.ts`, `connectSession` in `sessions/mcp-sessions.ts`
//! beside it, `mcpPermissionTools` in `mcp-tool-permissions.ts`, and `probeMcpServer` in
//! `apps/api/src/integrations/mcp-servers.ts`.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::Shared;
use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::fetch::LATE;
use rakazo_core::hosts::is_localhost_or_loopback_ip;
use rakazo_core::locks::hold;
use rakazo_core::logging::{Level, enrich, inherit};
use rakazo_db::query::Options;
use rakazo_db::value::Timestamp;
use rakazo_mcp::address::host_of;
use rakazo_mcp::failure::{HTTP, protocol_code, said, sanitize, wrong_address};
use rakazo_mcp::oauth::exchange::needs;
use rakazo_mcp::oauth::material::{Material, is_given, object};
use rakazo_mcp::oauth::sign_in::{Settings, SignIn};
use rakazo_mcp::oauth::{REAUTHORIZE, secrets};
use rakazo_mcp::session::Transport;
use rakazo_mcp::session::{Client, Server as Reached, Session};
use rakazo_mcp::tools::Tool;
use url::Url;

use super::address::{NO_COMMANDS, network, runs_commands};
use super::broker::store::sign_in;
use super::default_clients::{self, Clients};
use super::health::Seen;
use super::kept::{Sealed, sealed};
use super::sign_in::SignIn as Shown;
use super::{NO_REGISTRATION, Server};
use crate::integrations::permits;
use crate::models::outside::Asker;
use crate::organizations::{lock_managed, managed};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// How long a server has to answer the first message.
const CONNECT: Duration = Duration::from_secs(15);
pub const PENDING: &str = "Connect this server's account to check it.";
const UNCHECKED: &str = "Could not check this MCP server";
/// What a server calls when it takes a token no longer that has not ended yet.
const TOKEN_REFUSED: i64 = -32_302;
/// Runs several actions at once, whose rules apply to each.
const COMPOSIO_BATCH: &str = "COMPOSIO_MULTI_EXECUTE_TOOL";

/// Tries that are under way, so that whoever asks for the same meanwhile waits for them.
#[derive(Default)]
pub struct Probes(Mutex<HashMap<String, Shared<Probe>>>);
type Probe = Pin<Box<dyn Future<Output = Seen> + Send>>;

/// A tool's name among those of all of a member's servers.
pub fn tool_name(slug: &str, tool: &str) -> String {
    format!("mcp__{slug}__{tool}")
}

/// A server's tools as the member chooses which run without asking. Those that ask every time, or
/// for each of their actions, are only named for who shares the server.
fn listed(server: &Server, peer: &str, tools: &[Tool]) -> Vec<Value> {
    let mut listed = Vec::new();
    for tool in tools {
        let runs_several = peer.to_lowercase() == "executor"
            && tool.name == "call"
            && tool.input.get("properties").is_some_and(|properties| {
                properties
                    .as_object()
                    .is_some_and(|it| it.contains_key("calls"))
            });
        let goes_on = rakazo_core::js::trim(&tool.name).to_lowercase() == "resume";
        let is_choice = !(runs_several || goes_on || tool.name == COMPOSIO_BATCH);
        if !is_choice && server.organization.is_none() {
            continue;
        }
        let only_reads = match tool.destroys || runs_several {
            true => Some(false),
            false => tool.only_reads,
        };
        let description = tool.description.as_ref().unwrap_or(&tool.name);
        let mut shown = Object::from_iter([
            ("name", Value::from(tool.name.as_str())),
            ("description", description.as_str().into()),
        ]);
        if let Some(only_reads) = only_reads {
            shown.insert("readOnly", only_reads);
        }
        if is_choice {
            shown.insert("approvalKey", tool_name(&server.slug, &tool.name));
        }
        listed.push(shown.into());
    }
    listed
}

/// A failure as members read it.
fn explained(failure: &Failure, secrets: &[String]) -> String {
    let status = failure.status.filter(|status| (400..600).contains(status));
    match status.filter(|_| failure.is(HTTP)) {
        Some(status) => sanitize(&format!("HTTP {status}: {}", said(failure)), secrets),
        None => sanitize(&said(failure), secrets),
    }
}

/// A connection to a server, with the secrets that no message may repeat.
struct Connected {
    session: Session,
    secrets: Vec<String>,
}

fn secrets_of(material: &Material, defaults: &Clients) -> Vec<String> {
    let mut secrets = secrets::of(material);
    secrets.extend(defaults.secrets().map(str::to_owned));
    secrets
}

async fn credentials(call: &Call, server: &Server) -> Result<Material, Failure> {
    let Some(secret) = &server.secret else {
        return Ok(Material::default());
    };
    let found = find(call, server, secret).await;
    let sealed = found.map_err(Error::into_failure)?;
    sealed.opened(call).await
}

/// The credentials in this row, or those that a renewal put in its place.
async fn find(call: &Call, server: &Server, secret: &str) -> Result<Sealed, Error> {
    let (db, actor) = (&call.db, &call.actor);
    if let Some(sealed) = sealed(db, actor, secret).await? {
        return Ok(sealed);
    }
    let now = Server::here(db, actor, &server.id).await?;
    let now = now.filter(|now| now.revision == server.revision);
    let now = now.ok_or_else(|| Failure::new("MCP server changed while connecting"))?;
    let found = match &now.secret {
        Some(secret) => sealed(db, actor, secret).await?,
        None => None,
    };
    let message = "Secret changed during MCP connection; retry";
    Ok(found.ok_or_else(|| Failure::new(message))?)
}

impl Connected {
    async fn to(call: &Call, server: &Server) -> Result<Self, Failure> {
        let material = credentials(call, server).await?;
        let (defaults, _) = default_clients::all(call)
            .await
            .map_err(Error::into_failure)?;
        let secrets = secrets_of(&material, &defaults);
        let connected = open(call, server, material, defaults).await;
        // Only here is known what must not be repeated.
        let session = connected.map_err(|failure| match failure.is(REAUTHORIZE) {
            true => failure,
            false => Failure::new(sanitize(&said(&failure), &secrets)),
        })?;
        Ok(Self { session, secrets })
    }
}

async fn open(
    call: &Call,
    server: &Server,
    material: Material,
    defaults: Clients,
) -> Result<Session, Failure> {
    let endpoint = server.endpoint.as_deref();
    let endpoint = endpoint.filter(|endpoint| !endpoint.is_empty());
    let endpoint = endpoint.ok_or_else(|| Failure::new("MCP endpoint is required"))?;
    let url = Url::parse(endpoint).map_err(|_| wrong_address())?;
    let is_here = url.scheme() == "http" && is_localhost_or_loopback_ip(host_of(&url));
    let network = network(&Asker::of(call));
    let headers = secrets::headers(&material);
    let signs_in = material.oauth.is_some() && (!is_here || network.allow_private);
    let sign_in: Option<Arc<SignIn>> = signs_in.then(|| {
        let settings = Settings {
            allow_private: network.allow_private,
            defaults: Arc::new(defaults),
            endpoint: Some(endpoint.to_owned()),
            ..Settings::default()
        };
        sign_in(call, &server.id, material, settings)
    });
    let connect = || {
        let reached = Reached {
            url: endpoint,
            transport: match server.transport.as_str() {
                "sse" => Transport::Events,
                _ => Transport::Streamable,
            },
            headers: &headers,
            sign_in: sign_in.clone(),
            local_credentials: is_here,
        };
        let client = Client {
            name: "rakazo",
            asks: true,
        };
        Session::connect(reached, client, network.clone(), CONNECT)
    };
    match (connect().await, &sign_in) {
        (Err(failure), Some(sign_in)) if protocol_code(&failure) == Some(TOKEN_REFUSED) => {
            sign_in.replace_refused().await?;
            connect().await
        }
        (connected, _) => connected,
    }
}

async fn ask(call: &Call, server: &Server) -> Seen {
    if server.is_local() {
        return Seen::failed(NO_COMMANDS, Some(Timestamp::now()));
    }
    let failed = |message: String| Seen::failed(message, Some(Timestamp::now()));
    let connected = match Connected::to(call, server).await {
        Ok(connected) => connected,
        Err(failure) => return failed(explained(&failure, &[])),
    };
    let limits = call.services.outside.tools.limits;
    match connected.session.tools(limits).await {
        Ok(tools) => Seen {
            status: "ok",
            message: None,
            count: i32::try_from(tools.len()).ok(),
            at: Some(Timestamp::now()),
            tools: Some(listed(server, &connected.session.peer, &tools)),
        },
        Err(failure) => failed(explained(&failure, &connected.secrets)),
    }
}

/// Asks the server, or waits for who is asking it already.
async fn shared(call: &Call, server: &Server) -> Seen {
    let actor = &call.actor;
    let key = [&server.id, &actor.space_id, &actor.user_id].map(String::as_str);
    let key = format!("{} {}", key.join(" "), server.revision);
    let probe = {
        let mut probes = hold(&call.services.outside.tools.probes.0);
        let probe = probes.entry(key.clone()).or_insert_with(|| {
            let (call, server) = (call.clone(), server.clone());
            let work: Probe = Box::pin(async move {
                let limit = call.services.outside.tools.longest;
                let seen = tokio::time::timeout(limit, ask(&call, &server)).await;
                hold(&call.services.outside.tools.probes.0).remove(&key);
                seen.unwrap_or_else(|_| {
                    let late = Failure::named(LATE, "The operation was aborted due to timeout");
                    Seen::failed(said(&late), Some(Timestamp::now()))
                })
            });
            work.shared()
        });
        probe.clone()
    };
    probe.await
}

/// Whether anybody could ask the server, as nothing is kept that it wants to see.
fn is_open(server: &Server, sign_in: &Shown) -> bool {
    use super::sign_in::Status;
    !server.is_local()
        && !sign_in.bearer
        && sign_in.client.is_nullish()
        && !sign_in.default_client
        && sign_in.status != Status::Connected
        && server.headers.is_empty()
}

/// Asks the server. What comes of it is kept where `keeps` says so.
async fn check(call: &Call, server: &Server, sign_in: &Shown, keeps: bool) -> Result<Seen, Error> {
    let (services, revision) = (&call.services, server.revision);
    let endpoint = server.endpoint.as_deref();
    let endpoint = endpoint.filter(|endpoint| !endpoint.is_empty());
    if let Some(endpoint) = endpoint.filter(|_| is_open(server, sign_in)) {
        let defaults = default_clients::load(call).await?;
        if needs(endpoint, &defaults, network(&Asker::of(call)))
            .await
            .client
        {
            let seen = Seen::failed(NO_REGISTRATION, None);
            if keeps {
                seen.record(call, &server.id, revision).await;
            }
            return Ok(seen);
        }
    }
    let mut seen = shared(call, server).await;
    if keeps && seen.status == "ok" && server.refused_a_tool() {
        // Answering what it can do does not show that it does it.
        let count = seen.count;
        seen = Seen::failed(super::health::TOOL_REFUSED, seen.at);
        seen.count = count;
    } else if keeps {
        seen.record(call, &server.id, revision).await;
    }
    if keeps && seen.status == "ok" {
        services
            .signals
            .space_changed(&call.actor.space_id, "capabilities");
    }
    Ok(seen)
}

/// The same, which never fails.
async fn try_check(call: &Call, server: &Server, sign_in: &Shown, keeps: bool) -> Seen {
    match check(call, server, sign_in, keeps).await {
        Ok(seen) => seen,
        Err(_) => {
            let id = [("mcp.server.id", server.id.as_str().into())];
            let log = &call.services.log;
            log.emit(Level::Error, "mcp server probe failed", None, &id);
            let seen = Seen::failed(UNCHECKED, None);
            if keeps {
                seen.record(call, &server.id, server.revision).await;
            }
            seen
        }
    }
}

/// Whether the server is only worth asking after the member signed in to it.
async fn waits(call: &Call, server: &Server, sign_in: &Shown) -> Result<bool, Error> {
    use super::sign_in::Status;
    if sign_in.status == Status::Connected {
        return Ok(false);
    }
    let material = match &server.secret {
        Some(secret) => match sealed(&call.db, &call.actor, secret).await? {
            Some(sealed) => sealed.opened(call).await?,
            None => Material::default(),
        },
        None => Material::default(),
    };
    let mut set = ["env", "files"].into_iter();
    let needs_grant = set.any(|name| {
        let values = object(&material.fields, name).into_iter().flatten();
        let mut values = values.filter_map(|(_, value)| value.as_str());
        values.any(|value| !secrets::references(value).0.is_empty())
    });
    let headers = object(&material.fields, "headers");
    let has_client = !sign_in.client.is_nullish() || sign_in.default_client;
    Ok(needs_grant
        || (has_client
            && !is_given(material.fields.get("secret"))
            && headers.is_none_or(|headers| headers.is_empty())))
}

/// Asks a server that was just added or changed, while the member goes on. The server shows what is
/// known until then.
pub async fn begin(call: &Call, mut server: Server, sign_in: &Arc<Shown>) -> Result<Server, Error> {
    if !server.enabled {
        return Ok(server);
    }
    // Asking it is something members may do only where the Space allows the server.
    match permits::assert_server(&call.db, &call.actor, &server.permit()).await {
        Ok(()) => {}
        Err(Error::Client(_)) => return Ok(server),
        Err(error) => return Err(error),
    }
    if waits(call, &server, sign_in).await? {
        let seen = Seen::unknown(Some(PENDING), Some(Timestamp::now()));
        server.shows(call, &seen).await;
        return Ok(server);
    }
    begin_check(call, &server, sign_in);
    Ok(server)
}

fn begin_check(call: &Call, server: &Server, sign_in: &Arc<Shown>) {
    let (call, server, sign_in) = (call.clone(), server.clone(), sign_in.clone());
    let tasks = call.services.signals.tasks.clone();
    tasks.spawn(inherit(async move {
        try_check(&call, &server, &sign_in, true).await;
    }));
}

/// A server that the member can change, with the organization they manage.
async fn changeable(call: &Call, id: &str) -> Result<Option<Server>, Error> {
    let organization = managed(&call.db, &call.actor).await?;
    let server = Server::changeable(&call.db, &call.actor, id, organization.as_deref()).await?;
    if let Some(server) = &server {
        permits::assert_server(&call.db, &call.actor, &server.permit()).await?;
        if server.is_local() && runs_commands(&call.services) {
            return Err(Error::Elsewhere);
        }
    }
    Ok(server)
}

/// What the server can do now, for choosing which of it runs without asking.
pub async fn tools(call: &Call, id: &str) -> Result<Value, Error> {
    let gone = || ClientError::new(Kind::NotFound, "Resource not found");
    let server = changeable(call, id).await?.ok_or_else(gone)?;
    let sign_in = Shown::of_server(call, &server).await?;
    if waits(call, &server, &sign_in).await? {
        return Err(ClientError::new(Kind::Conflict, PENDING).into());
    }
    let seen = try_check(call, &server, &sign_in, false).await;
    // Who managed the organization may no longer do so.
    if server.organization.is_some() && managed(&call.db, &call.actor).await? != server.organization
    {
        return Err(gone().into());
    }
    match seen.tools {
        Some(tools) => Ok(tools.into()),
        None => {
            // That the server does not start or answer is its own state, which the message tells.
            enrich("error.expected", true);
            let message = seen.message.unwrap_or_else(|| UNCHECKED.to_owned());
            Err(ClientError::new(Kind::ServiceUnavailable, message).into())
        }
    }
}

/// Asks the server now, and answers it with what came of that.
pub async fn test(call: &Call, id: &str) -> Result<Value, Error> {
    let server = changeable(call, id).await?.ok_or(Error::Missing)?;
    let sign_in = Shown::of_server(call, &server).await?;
    let seen = if waits(call, &server, &sign_in).await? {
        Seen::unknown(Some(PENDING), None)
    } else {
        try_check(call, &server, &sign_in, false).await
    };
    let seen = Seen {
        at: Some(seen.at.unwrap_or_else(Timestamp::now)),
        ..seen
    };
    match finish(call, &server, &sign_in, Some(&seen)).await {
        Err(Error::Missing) => Err(Error::Missing),
        Err(error) => {
            let id = [("mcp.server.id", server.id.as_str().into())];
            let log = &call.services.log;
            log.error("mcp server health write failed", &error.into_failure(), &id);
            finish(call, &server, &sign_in, None).await
        }
        shown => shown,
    }
}

/// Keeps what was seen, if the member can still change the server.
async fn finish(
    call: &Call,
    server: &Server,
    sign_in: &Shown,
    seen: Option<&Seen>,
) -> Result<Value, Error> {
    let (id, actor) = (&server.id, &call.actor);
    let tx = call.db.begin(Options::default()).await?;
    let organization = match server.organization {
        Some(_) => lock_managed(&tx, actor).await?,
        None => None,
    };
    let organization = organization.as_deref();
    if let Some(seen) = seen {
        let of = (id.as_str(), server.revision);
        seen.write(&tx, actor, of, Some(organization)).await?;
    }
    let now = Server::changeable(&tx, actor, id, organization).await?;
    let mut now = now.ok_or(Error::Missing)?;
    tx.commit().await?;
    now.further.clear();
    Ok(now.shown(call, sign_in, organization).into())
}

/// Asks a server that the member just signed in to, if it still is as it was then.
pub fn begin_signed_in(call: &Call, id: &str, revision: i32) {
    let (call, id) = (call.clone(), id.to_owned());
    let tasks = call.services.signals.tasks.clone();
    tasks.spawn(inherit(async move {
        let check = async {
            let server = Server::here(&call.db, &call.actor, &id).await?;
            if let Some(server) = server.filter(|server| server.revision == revision) {
                let sign_in = Shown::of_server(&call, &server).await?.into();
                begin(&call, server, &sign_in).await?;
            }
            Ok::<_, Error>(())
        };
        if let Err(error) = check.await {
            let message = "mcp server probe after oauth failed";
            call.services.log.error(message, &error.into_failure(), &[]);
        }
    }));
}
