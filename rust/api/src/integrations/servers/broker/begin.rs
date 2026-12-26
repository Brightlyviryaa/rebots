//! Begins a sign-in to a tool server.

use std::sync::Arc;

use rakazo_core::failure::Failure;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};
use rakazo_mcp::failure::wrong_address;
use rakazo_mcp::oauth::exchange::{Exchange, drop_other_client};
use rakazo_mcp::oauth::issuers::GOOGLE;
use rakazo_mcp::oauth::material::{Material, expires_at, now, text};
use rakazo_mcp::oauth::sign_in::{Defer, Settings, SignIn};
use rakazo_mcp::oauth::{MISMATCH, needs_client};
use url::Url;
use uuid::Uuid;

use super::store::sign_in;
use super::{Waiting, kept, refuse, sweep, sweep_later};
use crate::integrations::presets::{endpoint, google_servers};
use crate::integrations::servers::Server;
use crate::integrations::servers::address::{network, told};
use crate::integrations::servers::default_clients;
use crate::integrations::servers::reuse::Source;
use crate::models::outside::Asker;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Where an app on the person's own machine takes the answer.
const LOOPBACK: &str = "http://127.0.0.1:53682/callback";
/// How many sign-ins may wait for one member in a Space.
const MOST: i64 = 100;
const NO_ADDRESS: &str = "MCP server endpoint is required for OAuth";

pub struct Asked<'a> {
    pub server: &'a str,
    /// The address the person saw.
    pub expected: Option<&'a str>,
    /// Which app takes the answer back; nothing is the web.
    pub app: Option<&'a str>,
    pub redirect: &'a str,
    /// Whether the app can take the answer on the person's own machine.
    pub captures_loopback: bool,
    pub bot: Option<&'a str>,
    pub card: Option<serde_json::Value>,
}

pub enum Begun {
    Connected,
    /// The server asked for no sign-in.
    NotAsked,
    Waits {
        session: String,
        address: String,
    },
}

pub enum Unbegun {
    /// The authorization server takes only clients that were registered beforehand.
    NeedsClient {
        revision: i32,
        server: Option<String>,
    },
    Other(Error),
}

impl<E: Into<Error>> From<E> for Unbegun {
    fn from(error: E) -> Self {
        Self::Other(error.into())
    }
}

/// A sign-in as it is about to begin.
struct Attempt {
    server: Server,
    material: Material,
    /// Where it begins: at the server, or at its authorization server for a command.
    target: String,
}

impl Attempt {
    async fn of(call: &Call, asked: &Asked<'_>) -> Result<(Self, default_clients::Clients), Error> {
        let server = Server::here(&call.db, &call.actor, asked.server).await?;
        let mut server = server
            .filter(|server| server.enabled)
            .ok_or_else(|| refuse(NO_ADDRESS))?;
        let expected = asked.expected.filter(|expected| !expected.is_empty());
        if expected.is_some() && endpoint(server.endpoint.as_deref()) != endpoint(expected) {
            let message = "The server address changed. Reopen the connection card.";
            return Err(refuse(message));
        }
        let mut material = kept(call, &server).await?;
        let defaults = default_clients::load(call).await?;
        if material.client().is_none()
            && material.tokens().is_none()
            && let Some(source) = Source::of(call, &server, &material, &defaults).await?
            && let Some((given, revision)) = source.give(call, &server).await?
        {
            material = given;
            server.revision = revision;
        }
        let bound = material.client();
        let bound = bound.and_then(|client| text(client, "authorization_server"));
        let target = server.endpoint.as_deref().or(bound);
        let target = target.ok_or_else(|| refuse(NO_ADDRESS))?.to_owned();
        let attempt = Self {
            server,
            material,
            target,
        };
        Ok((attempt, defaults))
    }
}

async fn waiting(call: &Call) -> Result<i64, Error> {
    let sql = r#"SELECT count(*) FROM "mcp_oauth_sessions" WHERE "spaceId" = $1 AND "userId" = $2"#;
    let params: [&dyn Param; 2] = [&call.actor.space_id, &call.actor.user_id];
    let row = call.db.first(sql, &params).await?;
    let count = row.map(|row| row.try_get(0)).transpose()?;
    Ok(count.unwrap_or(0))
}

/// What the app's answer starts with, by which the page that gets it knows the app.
fn prefix(app: Option<&str>) -> &'static str {
    match app {
        Some("mobile") => "mobile-",
        Some("desktop") => "desktop-",
        Some("exact") => "exact-",
        _ => "",
    }
}

pub async fn begin(call: &Call, asked: Asked<'_>) -> Result<Begun, Unbegun> {
    match attempt(call, &asked, asked.redirect).await? {
        Some(begun) => Ok(begun),
        // A client that was just registered can be registered with the other address instead.
        None => match attempt(call, &asked, LOOPBACK).await? {
            Some(begun) => Ok(begun),
            None => Err(refuse(super::GONE).into()),
        },
    }
}

/// Answers nothing where the server refused the address that takes the answer, and another may do.
async fn attempt(call: &Call, asked: &Asked<'_>, redirect: &str) -> Result<Option<Begun>, Unbegun> {
    let (attempt, defaults) = Attempt::of(call, asked).await?;
    let Attempt {
        server,
        mut material,
        target,
    } = attempt;
    sweep(&call.services).await?;
    if waiting(call).await? >= MOST {
        let message = "Too many pending MCP authorization attempts; wait and try again";
        return Err(refuse(message).into());
    }
    let session = format!("{}{}", prefix(asked.app), Uuid::new_v4());
    let endpoint = server.endpoint.as_deref();
    let defer = match drop_other_client(&mut material, redirect) {
        true => Defer::All,
        false => Defer::Nothing,
    };
    let client = material.client();
    let bound = client.and_then(|client| text(client, "authorization_server"));
    // A client that serves several servers goes by what its own authorization server says of itself.
    let is_shared = bound == Some(GOOGLE)
        && endpoint.is_some_and(|endpoint| google_servers().iter().any(|own| own == endpoint));
    let is_default =
        client.is_none() && material.registered().is_none() && defaults.lists(endpoint);
    let only_issuer = is_shared || is_default;
    if only_issuer && let Some(oauth) = &mut material.oauth {
        oauth.shift_remove("discoveryState");
    }
    let mut own = material.clone();
    if endpoint.is_none() {
        own.fields.shift_remove("secret");
        own.fields.shift_remove("headers");
    }
    let has_client = material.client().is_some();
    let network = network(&Asker::of(call));
    let settings = Settings {
        redirect: Some(redirect.to_owned()),
        state: Some(session.clone()),
        asks_person: true,
        another_account: server.account_of.is_some() && material.tokens().is_none(),
        allow_private: network.allow_private,
        endpoint: server.endpoint.clone(),
        defer,
        defaults: Arc::new(defaults),
    };
    let secrets = settings.defaults.clone();
    let sign_in = sign_in(call, &server.id, material, settings);
    let url = Url::parse(&target).map_err(|_| wrong_address())?;
    let exchange = Exchange::new(&url, &own, secrets.secrets(), network, !only_issuer);
    let exchange = exchange.map_err(told)?;
    let done = match endpoint {
        Some(_) => exchange.begin(&sign_in).await,
        None => at_issuer(&exchange, &sign_in, &target).await,
    };
    let leads_to = sign_in.leads_to();
    if let Err(failure) = done {
        if failure.is(MISMATCH) {
            return Err(told(failure).into());
        }
        let is_turned_away =
            !has_client && !exchange.refused_redirect() && exchange.refused_registration(&sign_in);
        if needs_client(&failure) || is_turned_away {
            let found = sign_in.discovery();
            let found = found.as_ref();
            return Err(Unbegun::NeedsClient {
                revision: server.revision,
                server: found
                    .and_then(|found| text(found, "authorizationServerUrl"))
                    .map(str::to_owned),
            });
        }
        if leads_to.is_none() {
            if asked.captures_loopback
                && redirect != LOOPBACK
                && !has_client
                && !sign_in.uses_default()
                && exchange.refused_redirect()
            {
                return Ok(None);
            }
            let message = "Could not start MCP OAuth";
            return Err(told(exchange.explained(&sign_in, failure, message)).into());
        }
    }
    let Some(address) = leads_to else {
        return Ok(Some(match sign_in.tokens().await {
            Some(_) => Begun::Connected,
            None => Begun::NotAsked,
        }));
    };
    let waiting = Waiting {
        material: sign_in.material(),
        card: asked.card.clone(),
    };
    let sealed = waiting.sealed(call, &session).await?;
    let sql = r#"INSERT INTO "mcp_oauth_sessions"
            ("id", "serverId", "spaceId", "userId", "endpoint", "redirectUri", "oauthCiphertext", "botId", "createdAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)"#;
    let params: [&dyn Param; 9] = [
        &session,
        &server.id,
        &call.actor.space_id,
        &call.actor.user_id,
        &target,
        &redirect,
        &sealed,
        &asked.bot,
        &Timestamp::now(),
    ];
    call.db.execute(sql, &params).await?;
    sweep_later(call);
    Ok(Some(Begun::Waits {
        session,
        address: address.into(),
    }))
}

/// A command has no address of its own. Its tokens are renewed first when they are about to end, and
/// where that does not help the person signs in again, as the command could not start.
async fn at_issuer(
    exchange: &Exchange,
    sign_in: &Arc<SignIn>,
    target: &str,
) -> Result<(), Failure> {
    let tokens = sign_in.tokens().await;
    let held = sign_in.material();
    let ends = held.oauth.as_ref().and_then(expires_at);
    #[allow(clippy::cast_precision_loss)]
    let is_over = ends.is_some_and(|ends| now() as f64 >= ends);
    if tokens.is_some() && !is_over {
        return Ok(());
    }
    exchange.at_issuer(sign_in, target, None).await
}
