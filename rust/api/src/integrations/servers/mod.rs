//! The tool servers members and their organizations added. Mirrors
//! `apps/api/src/integrations/mcp-servers.ts` and `mcpServerHealthDto` in
//! `packages/adapters/src/mcp/mcp-server-health.ts`.

pub mod accounts;
pub mod address;
pub mod app_card;
pub mod assignments;
pub mod broker;
pub mod cards;
pub mod connect;
pub mod create;
pub mod default_clients;
pub mod health;
pub mod kept;
pub mod moves;
pub mod oauth;
pub mod organization;
pub mod probe;
pub mod remove;
pub mod reuse;
pub mod save;
pub mod sign_in;

use std::collections::HashMap;

use rakazo_contract::issue::Segment;
use rakazo_contract::value::{Object, Value};
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};
use rakazo_mcp::oauth::material::Material;
use serde_json::Value as Json;

use self::sign_in::{SignIn, Status, is_one_client, materials};
use super::permits::Server as Permit;
use super::presets::{google_servers, logo, needs_client};
use super::{own_server, server_in};
use crate::auth::session::Actor;
use crate::availability::Availability;
use crate::organizations::managed;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::stored::Column;

const TOOLS: Column = Column {
    table: "mcp_servers",
    name: "organizationTools",
    procedure: "mcp/servers/list",
    path: &["organizationTools"],
};
/// The server takes only clients that were registered with it beforehand, and has none.
const CLIENT_REQUIRED: &str = "MCP_OAUTH_CLIENT_REQUIRED";
const NO_REGISTRATION: &str =
    "Incompatible auth server: does not support dynamic client registration";
const HEALTH: [&str; 4] = ["unknown", "installing", "ok", "error"];

/// What `Server::read` reads, of servers named `item`.
const COLUMNS: &str = r#"item."id", item."spaceId", item."userId", item."organizationId", item."organizationTools",
    item."slug", item."name", item."description", item."transport", item."endpoint", item."command", item."args",
    item."hasArgs", item."env", item."files", item."headers", item."secretId", item."installId", item."accountOfId",
    item."allSpaces", item."allBots", item."enabled", item."verbatimResults", item."revision", item."healthStatus",
    item."healthMessage", item."healthToolCount", item."healthCheckedAt", item."createdAt", item."updatedAt",
    ARRAY(SELECT placed."spaceId" FROM "mcp_server_spaces" AS placed WHERE placed."serverId" = item."id" ORDER BY placed."spaceId")"#;

#[derive(Clone)]
struct Health {
    status: String,
    message: Option<String>,
    tools: Option<i32>,
    checked: Option<Timestamp>,
}

impl Health {
    /// From four columns, the first of which is this one.
    fn read(row: &Row, first: usize) -> Result<Self, Error> {
        Ok(Self {
            status: row.try_get(first)?,
            message: row.try_get(first + 1)?,
            tools: row.try_get(first + 2)?,
            checked: row.try_get(first + 3)?,
        })
    }
}

#[derive(Clone)]
pub struct Server {
    pub id: String,
    space: Option<String>,
    pub user: Option<String>,
    pub organization: Option<String>,
    /// The tools the organization lets its members' bots use; nothing stands for all.
    tools: Option<Json>,
    pub slug: String,
    pub name: String,
    description: String,
    transport: String,
    pub endpoint: Option<String>,
    command: Option<String>,
    /// The arguments of its command where an earlier release stored them here.
    args: Vec<String>,
    has_args: bool,
    /// The names of what is set for it, as its values are never shown.
    env: Vec<String>,
    files: Vec<String>,
    headers: Vec<String>,
    pub secret: Option<String>,
    install: Option<String>,
    pub account_of: Option<String>,
    all_spaces: bool,
    all_bots: bool,
    enabled: bool,
    verbatim: bool,
    revision: i32,
    health: Health,
    created: Timestamp,
    updated: Timestamp,
    further: Vec<String>,
}

fn keys(stored: Option<Json>) -> Vec<String> {
    let stored = Value::from(stored.unwrap_or_default());
    let entries = stored.as_object().map(Object::keys);
    entries.into_iter().flatten().map(str::to_owned).collect()
}

impl Server {
    fn read(row: &Row) -> Result<Self, Error> {
        let args: Option<Json> = row.try_get(11)?;
        let args = args.as_ref().and_then(Json::as_array).into_iter().flatten();
        let args: Vec<String> = args.filter_map(Json::as_str).map(str::to_owned).collect();
        let has_args: bool = row.try_get(12)?;
        Ok(Self {
            id: row.try_get(0)?,
            space: row.try_get(1)?,
            user: row.try_get(2)?,
            organization: row.try_get(3)?,
            tools: row.try_get(4)?,
            slug: row.try_get(5)?,
            name: row.try_get(6)?,
            description: row.try_get(7)?,
            transport: row.try_get(8)?,
            endpoint: row.try_get(9)?,
            command: row.try_get(10)?,
            has_args: has_args || !args.is_empty(),
            args,
            env: keys(row.try_get(13)?),
            files: keys(row.try_get(14)?),
            headers: keys(row.try_get(15)?),
            secret: row.try_get(16)?,
            install: row.try_get(17)?,
            account_of: row.try_get(18)?,
            all_spaces: row.try_get(19)?,
            all_bots: row.try_get(20)?,
            enabled: row.try_get(21)?,
            verbatim: row.try_get(22)?,
            revision: row.try_get(23)?,
            health: Health::read(row, 24)?,
            created: row.try_get(28)?,
            updated: row.try_get(29)?,
            further: row.try_get(30)?,
        })
    }

    /// The servers, named `item`, that a condition over the parameters leaves.
    pub async fn all(
        db: &impl Queries,
        condition: &str,
        params: &[&dyn Param],
    ) -> Result<Vec<Self>, Error> {
        let sql = format!(r#"SELECT {COLUMNS} FROM "mcp_servers" AS item WHERE {condition}"#);
        let rows = db.rows(&sql, params).await?;
        rows.iter().map(Self::read).collect()
    }

    /// The one with this id, if the member's bots reach it here.
    pub async fn here(db: &impl Queries, actor: &Actor, id: &str) -> Result<Option<Self>, Error> {
        let here = format!(r#"item."id" = $3 AND {}"#, server_in("item"));
        let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &id];
        Ok(Self::all(db, &here, &params).await?.pop())
    }

    /// The one with this id, if it is the member's own or of the organization they manage.
    pub async fn changeable(
        db: &impl Queries,
        actor: &Actor,
        id: &str,
        organization: Option<&str>,
    ) -> Result<Option<Self>, Error> {
        let own = own_server("item");
        let own = format!(r#"item."id" = $3 AND ({own} OR item."organizationId" = $4)"#);
        let params: [&dyn Param; 4] = [&actor.space_id, &actor.user_id, &id, &organization];
        Ok(Self::all(db, &own, &params).await?.pop())
    }

    /// The server as what limits members knows it.
    pub fn permit(&self) -> Permit {
        Permit {
            id: self.id.clone(),
            install: self.install.clone(),
            is_shared: self.organization.is_some(),
        }
    }

    /// Whether it runs as a command on this machine.
    pub fn is_local(&self) -> bool {
        self.transport == "stdio"
    }

    fn health(&self, has_default_client: bool) -> Object {
        let Health {
            status,
            message,
            tools,
            checked,
        } = &self.health;
        let status = HEALTH.iter().find(|known| *known == status);
        let status = status.copied().unwrap_or("unknown");
        let refused = message
            .as_ref()
            .is_some_and(|message| message.contains(NO_REGISTRATION));
        let needs_client = status == "error" && refused;
        if needs_client && has_default_client {
            return unknown();
        }
        [
            ("status", Value::from(status)),
            ("message", message.clone().into()),
            ("code", needs_client.then_some(CLIENT_REQUIRED).into()),
            ("toolCount", tools.map(f64::from).into()),
            ("checkedAt", checked.map(Timestamp::iso).into()),
        ]
        .into_iter()
        .collect()
    }

    /// The server as the member reads it, who manages `organization` here.
    pub fn shown(&self, call: &Call, sign_in: &SignIn, organization: Option<&str>) -> Object {
        let (space, site) = (&call.actor.space_id, &call.services.site);
        let endpoint = self.endpoint.as_deref();
        let is_shared = self.organization.is_some();
        let manageable = !is_shared || self.organization.as_deref() == organization;
        // Some of these list their tools to anyone, which allows nobody to use them.
        let lacks_grant = !self.is_local()
            && sign_in.status != Status::Connected
            && !sign_in.bearer
            && !sign_in.headers
            && needs_client(endpoint);
        let mut health = self.health(sign_in.default_client);
        if lacks_grant && !sign_in.client.is_truthy() && !sign_in.default_client {
            health.insert("status", "error");
            health.insert("code", CLIENT_REQUIRED);
            health.insert("message", NO_REGISTRATION);
        }
        let status = match sign_in.status {
            _ if lacks_grant => "reconnect",
            // A saved token that works needs no sign-in.
            Status::Reconnect
                if sign_in.bearer && !self.is_local() && self.health.status == "ok" =>
            {
                "none"
            }
            Status::Reconnect => "reconnect",
            Status::Connected => "connected",
            Status::Unused => "none",
        };
        let transport = match self.transport.as_str() {
            known @ ("sse" | "stdio") => known,
            // Other spellings are of the one that remains.
            _ => "streamable_http",
        };
        let authorization_server = match manageable {
            true => sign_in.authorization_server.clone(),
            false => Value::Null,
        };
        // An organization's server is in no one Space, and reads as in the member's.
        let home = self.space.as_ref().unwrap_or(space);
        let placed = Availability::new(Some(home), self.all_spaces, self.further.clone());
        let mut shown: Object = [
            ("id", Value::from(self.id.as_str())),
            ("spaceId", home.as_str().into()),
            ("slug", self.slug.as_str().into()),
            ("name", self.name.as_str().into()),
            ("description", self.description.as_str().into()),
            ("transport", transport.into()),
            ("endpoint", self.endpoint.clone().into()),
            ("logo", logo(endpoint).into()),
            ("command", self.command.clone().into()),
            ("hasArgs", self.has_args.into()),
            ("envKeys", self.env.clone().into()),
            ("fileKeys", self.files.clone().into()),
            ("headerKeys", self.headers.clone().into()),
            ("installId", self.install.clone().into()),
            (
                "hasSecret",
                (self.secret.is_some() && sign_in.credential).into(),
            ),
            ("oauthStatus", status.into()),
            ("oauthClientId", sign_in.client.clone()),
            ("oauthAuthorizationServer", authorization_server),
            ("oauthRedirectUri", site.page("/mcp/oauth/callback").into()),
            ("accountOfId", self.account_of.clone().into()),
            ("enabled", self.enabled.into()),
            ("verbatimResults", self.verbatim.into()),
            ("revision", f64::from(self.revision).into()),
            ("health", health.into()),
            ("availability", placed.shown()),
            ("allBots", self.all_bots.into()),
            ("organization", is_shared.into()),
            ("manageable", manageable.into()),
            ("createdAt", self.created.iso().into()),
            ("updatedAt", self.updated.iso().into()),
        ]
        .into_iter()
        .collect();
        if is_shared && manageable {
            let tools = self.tools.clone().filter(|tools| !tools.is_null());
            let tools = tools.map(|tools| {
                let tools = TOOLS.read(&call.services, &self.id, &tools.into());
                tools.unwrap_or_else(|| Vec::<Value>::new().into())
            });
            shown.insert("organizationTools", tools.unwrap_or(Value::Null));
        }
        shown
    }
}

/// Nothing has tried to reach the server yet.
fn unknown() -> Object {
    let mut health: Object = [("status", "unknown")].into_iter().collect();
    for field in ["message", "code", "toolCount", "checkedAt"] {
        health.insert(field, Value::Null);
    }
    health
}

/// The servers the member's bots reach in this Space. One whose row is broken is left out, so that
/// the others still show.
pub async fn list(call: &Call) -> Result<Value, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let here = format!(
        r#"{} ORDER BY item."name", item."createdAt""#,
        server_in("item")
    );
    let servers = Server::all(&call.db, &here, &[space, user]).await?;
    if servers.is_empty() {
        return Ok(Vec::<Value>::new().into());
    }
    let organization = managed(&call.db, &call.actor).await?;
    let secrets: Vec<String> = servers
        .iter()
        .filter_map(|server| server.secret.clone())
        .collect();
    let materials = materials(call, &secrets).await?;
    let defaults = default_clients::load(call).await?;
    let none = Material::default();
    let mut shown = Vec::with_capacity(servers.len());
    for server in &servers {
        let material = server.secret.as_ref().and_then(|id| materials.get(id));
        let material = material.unwrap_or(&none);
        let sign_in = SignIn::of(material, &defaults, server.endpoint.as_deref());
        let one = Value::from(server.shown(call, &sign_in, organization.as_deref()));
        match call.services.contract.shape("mcp/server", &one) {
            Ok(Value::Object(one)) => shown.push(one),
            Ok(_) => {}
            Err(issues) => {
                let issues = issues.iter().map(|issue| {
                    let path = issue.path().map(|segment| match segment {
                        Segment::Key(key) => key.clone(),
                        Segment::Index(index) => index.to_string(),
                    });
                    let path = path.collect::<Vec<_>>().join(".");
                    format!("{path}: {}", issue.message())
                });
                let fields = [
                    ("mcp.server.id", server.id.as_str().into()),
                    ("issues", issues.collect::<Vec<_>>().join("; ").into()),
                ];
                let message = "Skipping MCP server row that fails the output schema";
                call.services.log.warn(message, &fields);
            }
        }
    }
    offer_sign_in(&mut shown);
    Ok(shown
        .into_iter()
        .map(Value::from)
        .collect::<Vec<_>>()
        .into())
}

/// An account may have been checked before the server it is of had a client. It can be signed in to
/// with that one now, so it asks for none of its own.
fn offer_sign_in(servers: &mut [Object]) {
    let is = |server: &Object, name: &str| server.get(name).is_some_and(Value::is_truthy);
    let text = |server: &Object, name: &str| {
        let text = server.get(name).and_then(Value::as_str);
        text.map(str::to_owned)
    };
    let by_id: HashMap<String, usize> = servers
        .iter()
        .enumerate()
        .filter_map(|(index, server)| Some((text(server, "id")?, index)))
        .collect();
    let mut found = Vec::new();
    for (index, account) in servers.iter().enumerate() {
        let health = account.get("health").unwrap_or(&Value::Undefined);
        let headers = account.get("headerKeys").and_then(Value::as_array);
        if health.at("code").as_str() != Some(CLIENT_REQUIRED)
            || is(account, "oauthClientId")
            || is(account, "organization")
            || headers.is_some_and(|headers| !headers.is_empty())
        {
            continue;
        }
        let endpoint = text(account, "endpoint");
        let serves = if is(account, "accountOfId") {
            let parent = text(account, "accountOfId").and_then(|id| by_id.get(&id));
            parent
                .and_then(|at| servers.get(*at))
                .is_some_and(|parent| {
                    !is(parent, "organization")
                        && is(parent, "enabled")
                        && !is(parent, "accountOfId")
                        && text(parent, "endpoint") == endpoint
                        && needs_client(endpoint.as_deref())
                        && is(parent, "oauthClientId")
                        && is(parent, "oauthAuthorizationServer")
                })
        } else if endpoint
            .as_ref()
            .is_some_and(|own| google_servers().contains(own))
        {
            let others = servers.iter().filter(|other| {
                let own = text(other, "endpoint");
                is(other, "enabled")
                    && !is(other, "organization")
                    && !is(other, "accountOfId")
                    && own != endpoint
                    && own.is_some_and(|own| google_servers().contains(&own))
            });
            is_one_client(others.filter_map(|other| {
                let part = |name: &str| other.get(name).and_then(Value::as_str);
                Some((part("oauthClientId")?, part("oauthAuthorizationServer")?))
            }))
        } else {
            false
        };
        if serves {
            found.push(index);
        }
    }
    for index in found {
        if let Some(account) = servers.get_mut(index) {
            account.insert("health", unknown());
        }
    }
}
