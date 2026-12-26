//! Clients an administrator registered with authorization servers for everyone who signs in to a
//! tool server here, which administrators may change. Mirrors
//! `apps/api/src/integrations/mcp-default-clients.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::json_text;
use rakazo_core::secrets::Secret;
use rakazo_db::query::{Isolation, Options, Queries, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};
pub use rakazo_mcp::oauth::default_clients::{Client, Clients};
use url::Url;

use crate::auth::admins::require_admin;
use crate::auth::audit::{self, Event};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;

pub const ENV: &str = "MCP_OAUTH_DEFAULT_CLIENTS";
/// They lie beside the credentials of the integration providers.
pub const ROW: &str = "mcp-oauth-default-clients";
const RECORD: &str = "integration-provider:mcp-oauth-default-clients";

fn shown(clients: &Clients, from_environment: bool) -> Value {
    let clients = clients.0.iter().map(|(issuer, client)| {
        let client: Object = [
            ("issuer", Value::from(issuer.as_str())),
            ("clientId", client.id.as_str().into()),
            ("secretSaved", client.secret.is_some().into()),
            ("servers", client.servers.clone().into()),
            ("scope", client.scope.clone().into()),
            ("authorizationParams", client.params.clone().into()),
        ]
        .into_iter()
        .collect();
        Value::from(client)
    });
    let shown = [
        ("clients", Value::from(clients.collect::<Vec<_>>())),
        ("fromEnvironment", from_environment.into()),
    ];
    shown.into_iter().collect::<Object>().into()
}

/// The administrators' copy.
struct Saved {
    ciphertext: String,
    clients: Clients,
    is_readable: bool,
}

async fn saved(call: &Call) -> Result<Option<Saved>, Error> {
    let sql = r#"SELECT "ciphertext" FROM "integration_provider_configs" WHERE "id" = $1"#;
    let Some(row) = call.db.first(sql, &[&ROW]).await? else {
        return Ok(None);
    };
    let ciphertext: String = row.try_get(0)?;
    let opened = call.services.sealer.open(&ciphertext, RECORD).await;
    let parsed =
        opened.and_then(|raw| Clients::parse(&raw, "Saved default clients").map_err(Failure::new));
    let is_readable = parsed.is_ok();
    let clients = parsed.unwrap_or_else(|failure| {
        // Everyone's servers read this, so a copy that cannot be read stands for none, which an
        // administrator can still save over.
        let name = [("error.name", failure.name().into())];
        let log = &call.services.log;
        log.warn("mcp_default_clients.unreadable", &name);
        Clients::default()
    });
    Ok(Some(Saved {
        ciphertext,
        clients,
        is_readable,
    }))
}

/// The clients in use: those that administrators saved, or else the environment's.
pub async fn load(call: &Call) -> Result<Clients, Error> {
    Ok(all(call).await?.0)
}

/// The same, and whether one that is missing was removed, rather than not readable.
pub async fn all(call: &Call) -> Result<(Clients, bool), Error> {
    Ok(match saved(call).await? {
        Some(saved) => (saved.clients, saved.is_readable),
        None => (call.services.site.default_clients.clone(), true),
    })
}

fn has_own(call: &Call) -> bool {
    !call.services.site.default_clients.0.is_empty()
}

pub async fn list(call: &Call) -> Result<Value, Error> {
    require_admin(call).await?;
    let saved = saved(call).await?;
    let from_environment = saved.is_none() && has_own(call);
    let clients = saved.map(|saved| saved.clients).unwrap_or_default();
    Ok(shown(&clients, from_environment))
}

/// Adds a client, or replaces the one of its authorization server. The first one saved replaces the
/// environment's, as other settings that administrators save do.
pub async fn save(call: &Call, input: &Value) -> Result<Value, Error> {
    require_admin(call).await?;
    let address =
        |address: &str| Url::parse(address).map_err(|error| Failure::new(error.to_string()));
    let issuer: String = address(given(input, "issuer"))?.into();
    let servers = input.at("servers").as_array().unwrap_or_default();
    let servers = servers.iter().filter_map(Value::as_str).map(|server| {
        // Only the origin says which servers may use it, so the address of one will do.
        Ok::<_, Failure>(address(server)?.origin().ascii_serialization())
    });
    let servers = servers.collect::<Result<Vec<_>, _>>()?;
    let text = |name: &str| {
        let text = input.at(name).as_str().filter(|text| !text.is_empty());
        text.map(str::to_owned)
    };
    let client = Client {
        id: given(input, "clientId").to_owned(),
        secret: text("clientSecret").map(Secret::new),
        scope: text("scope"),
        params: text("authorizationParams"),
        servers,
    };
    replace(call, |clients| {
        let mut client = client;
        let known = clients.0.iter().position(|(known, _)| *known == issuer);
        let known = known.map(|at| clients.0.remove(at).1);
        // Without a new secret the client keeps the one it has.
        let kept = known.filter(|known| known.id == client.id);
        client.secret = client.secret.or(kept.and_then(|known| known.secret));
        clients.0.push((issuer, client));
    })
    .await
}

/// Without any left, the environment's are in use again.
pub async fn remove(call: &Call, issuer: &str) -> Result<Value, Error> {
    require_admin(call).await?;
    let issuer = Url::parse(issuer).map_or_else(|_| issuer.to_owned(), String::from);
    replace(call, |clients| {
        clients.0.retain(|(known, _)| *known != issuer)
    })
    .await
}

async fn replace(call: &Call, change: impl FnOnce(&mut Clients)) -> Result<Value, Error> {
    let before = saved(call).await?;
    let mut clients = before
        .as_ref()
        .map(|saved| saved.clients.clone())
        .unwrap_or_default();
    change(&mut clients);
    // The same rules as for the environment's.
    let raw = json_text(&clients.stored());
    let clients = Clients::parse(&raw, "Default client")
        .map_err(|problem| ClientError::new(Kind::BadRequest, problem))?;
    let is_empty = clients.0.is_empty();
    let Some(event) = (match (&before, is_empty) {
        (None, true) => None,
        (None, false) => Some("credential.created"),
        (Some(_), true) => Some("credential.deleted"),
        (Some(_), false) => Some("credential.changed"),
    }) else {
        return list(call).await;
    };
    let sealed = if is_empty {
        None
    } else {
        let raw = json_text(&clients.stored());
        Some(call.services.sealer.seal(&raw, RECORD).await?)
    };
    let expected = before.map(|saved| saved.ciphertext);
    let options = || Options {
        isolation: Isolation::Serializable,
        ..Options::default()
    };
    retry_conflicts(async || {
        let tx = call.db.begin(options()).await?;
        let sql = r#"SELECT "ciphertext" FROM "integration_provider_configs" WHERE "id" = $1"#;
        let now = tx.first(sql, &[&ROW]).await?;
        let now: Option<String> = now.map(|row| row.try_get(0)).transpose()?;
        if now != expected {
            // Another administrator saved meanwhile, whose change would be lost.
            let message = "The default clients changed. Try again.";
            return Err(ClientError::new(Kind::Conflict, message).into());
        }
        if let Some(sealed) = &sealed {
            let sql = r#"INSERT INTO "integration_provider_configs" ("id", "ciphertext", "updatedAt")
                VALUES ($1, $2, $3)
                ON CONFLICT ("id") DO UPDATE SET "ciphertext" = $2, "updatedAt" = $3"#;
            let params: [&dyn Param; 3] = [&ROW, sealed, &Timestamp::now()];
            tx.execute(sql, &params).await?;
        } else {
            let sql = r#"DELETE FROM "integration_provider_configs" WHERE "id" = $1"#;
            tx.execute(sql, &[&ROW]).await?;
        }
        tx.commit().await?;
        Ok::<_, Error>(())
    })
    .await?;
    let metadata = [
        ("procedure", "mcp.defaultClients"),
        ("kind", "mcp_oauth_default_clients"),
    ];
    let metadata = metadata.map(|(name, value)| (name.to_owned(), value.into()));
    let event = Event {
        name: event,
        metadata: metadata.into_iter().collect(),
    };
    let services = &call.services;
    audit::record(
        &services.db,
        &services.log,
        &call.actor,
        &call.caller,
        &event,
    )
    .await;
    Ok(shown(&clients, is_empty && has_own(call)))
}
