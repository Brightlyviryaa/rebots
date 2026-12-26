//! Clients an administrator registered with authorization servers for everyone who signs in to a
//! tool server here. Mirrors `packages/adapters/src/mcp/oauth/mcp-oauth-default-clients.ts` and
//! `apps/api/src/integrations/mcp-default-clients.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, length, parse_json, trim};
use rakazo_core::secrets::Secret;
use rakazo_db::query::{Isolation, Options, Queries, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};
use serde_json::json;
use url::Url;
use url::form_urlencoded::parse as parse_query;

use crate::auth::admins::require_admin;
use crate::auth::audit::{self, Event};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;

pub const ENV: &str = "MCP_OAUTH_DEFAULT_CLIENTS";
/// They lie beside the credentials of the integration providers.
pub const ROW: &str = "mcp-oauth-default-clients";
const RECORD: &str = "integration-provider:mcp-oauth-default-clients";
/// A shorter secret can be part of unrelated text, which hiding it would spoil.
const SHORTEST_SECRET: usize = 8;
const LONGEST_PARAMS: usize = 1000;
/// What the sign-in sets itself.
const FLOW_PARAMS: [&str; 8] = [
    "response_type",
    "client_id",
    "redirect_uri",
    "scope",
    "state",
    "code_challenge",
    "code_challenge_method",
    "resource",
];

#[derive(Clone)]
struct Client {
    id: String,
    secret: Option<Secret>,
    scope: Option<String>,
    params: Option<String>,
    /// The origins of the servers that may use it.
    servers: Vec<String>,
}

/// The clients by the address of their authorization server.
#[derive(Clone, Default)]
pub struct Clients(Vec<(String, Client)>);

/// An https address without credentials, query or fragment.
fn plain(address: &str) -> Option<Url> {
    let url = Url::parse(address).ok()?;
    let is_plain = url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none_or(str::is_empty)
        && url.query().is_none_or(str::is_empty)
        && url.fragment().is_none_or(str::is_empty);
    is_plain.then_some(url)
}

fn origin(address: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    Some(url.origin().ascii_serialization())
}

/// Whether further parameters of a sign-in set what the sign-in sets itself.
fn overrides_flow(params: &str) -> bool {
    let params = trim(params);
    let params = params.strip_prefix('?').unwrap_or(params);
    parse_query(params.as_bytes()).any(|(name, _)| FLOW_PARAMS.contains(&name.as_ref()))
}

impl Client {
    /// The client, or what is wrong with it, which never repeats what was written.
    fn read(given: &serde_json::Value) -> Result<Self, String> {
        let serde_json::Value::Object(fields) = given else {
            return Err("Invalid input: expected object".into());
        };
        let mut problems = Vec::new();
        let mut text = |name: &str, required: bool| match fields.get(name) {
            Some(serde_json::Value::String(text)) => Some(text.clone()),
            None if !required => None,
            _ => {
                problems.push(format!("{name}: Invalid input: expected string"));
                None
            }
        };
        let id = text("client_id", true).map(|id| trim(&id).to_owned());
        let secret = text("client_secret", false);
        let scope = text("scope", false).map(|scope| trim(&scope).to_owned());
        let params = text("authorization_params", false);
        for (name, value) in [("client_id", &id), ("scope", &scope)] {
            if value.as_ref().is_some_and(String::is_empty) {
                let least = "Too small: expected string to have >=1 characters";
                problems.push(format!("{name}: {least}"));
            }
        }
        if secret
            .as_ref()
            .is_some_and(|secret| length(secret) < SHORTEST_SECRET)
        {
            problems.push(format!(
                "client_secret: Too small: expected string to have >={SHORTEST_SECRET} characters"
            ));
        }
        if let Some(params) = &params {
            if length(params) > LONGEST_PARAMS {
                problems.push(format!(
                    "authorization_params: Too big: expected string to have <={LONGEST_PARAMS} characters"
                ));
            }
            if overrides_flow(params) {
                problems.push(
                    "authorization_params: must not set the OAuth flow's own parameters".into(),
                );
            }
        }
        let servers = fields.get("servers").and_then(|servers| servers.as_array());
        let servers = servers.and_then(|servers| {
            let texts = servers
                .iter()
                .map(|server| Some(server.as_str()?.to_owned()));
            texts.collect::<Option<Vec<_>>>()
        });
        match &servers {
            None => problems.push("servers: Invalid input: expected array of strings".into()),
            Some(servers) if servers.is_empty() => {
                problems.push("servers: Too small: expected array to have >=1 items".into());
            }
            Some(_) => {}
        }
        let known = [
            "client_id",
            "client_secret",
            "scope",
            "authorization_params",
            "servers",
        ];
        let unknown = fields.keys().filter(|name| !known.contains(&name.as_str()));
        problems.extend(unknown.map(|name| format!("Unrecognized key: {}", json_text(name))));
        match (id, servers) {
            (Some(id), Some(servers)) if problems.is_empty() => Ok(Self {
                id,
                secret: secret.map(Secret::new),
                scope,
                params,
                servers,
            }),
            _ => Err(problems.join("; ")),
        }
    }

    fn stored(&self) -> serde_json::Value {
        let secret = self.secret.as_ref().map(Secret::reveal);
        let given = [
            ("client_id", Some(json!(self.id))),
            ("client_secret", secret.map(|secret| json!(secret))),
            ("scope", self.scope.as_ref().map(|scope| json!(scope))),
            (
                "authorization_params",
                self.params.as_ref().map(|params| json!(params)),
            ),
            ("servers", Some(json!(self.servers))),
        ];
        let given = given.into_iter();
        let given = given.filter_map(|(name, value)| Some((name.to_owned(), value?)));
        serde_json::Value::Object(given.collect())
    }
}

impl Clients {
    /// Reads them from the environment or an administrator's copy. What is wrong with them is said
    /// without repeating a value, as they hold secrets.
    pub fn parse(raw: &str, source: &str) -> Result<Self, String> {
        if trim(raw).is_empty() {
            return Ok(Self::default());
        }
        let Ok(serde_json::Value::Object(given)) = parse_json(raw) else {
            return Err(format!(
                "{source} must be a JSON object keyed by authorization server issuer"
            ));
        };
        let mut clients: Vec<(String, Client)> = Vec::with_capacity(given.len());
        for (issuer, client) in &given {
            let issuer = plain(issuer).map(String::from).ok_or_else(|| {
                format!(
                    "{source} keys must be https issuer URLs without credentials, query or fragment"
                )
            })?;
            let entry = format!("{source} entry {}", json_text(&issuer));
            let mut client =
                Client::read(client).map_err(|problems| format!("{entry}: {problems}"))?;
            let mut origins: Vec<String> = Vec::with_capacity(client.servers.len());
            for server in &client.servers {
                let url = plain(server).filter(|url| {
                    let host = url.host_str().unwrap_or_default();
                    url.path() == "/" && !host.contains('*')
                });
                let origin = url.map(|url| url.origin().ascii_serialization());
                let origin = origin.ok_or_else(|| {
                    format!(
                        "{entry}: servers must be https origins without credentials, path, query or fragment"
                    )
                })?;
                if !origins.contains(&origin) {
                    origins.push(origin);
                }
            }
            client.servers = origins;
            if clients.iter().any(|(known, _)| *known == issuer) {
                return Err(format!(
                    "{source} lists {} more than once",
                    json_text(&issuer)
                ));
            }
            clients.push((issuer, client));
        }
        Ok(Self(clients))
    }

    fn stored(&self) -> serde_json::Value {
        let clients = self.0.iter();
        let clients = clients.map(|(issuer, client)| (issuer.clone(), client.stored()));
        serde_json::Value::Object(clients.collect())
    }

    /// Whether one is for this server and the authorization server that discovery found, so that
    /// its secret goes nowhere else. A server that answered discovery itself has not proved that it
    /// speaks for another one: where it names itself as what takes the secret, there is none.
    fn matches(&self, discovery: &Value, server: &str) -> bool {
        let Some(issuer) = discovery.at("authorizationServerUrl").as_str() else {
            return false;
        };
        let Ok(issuer) = Url::parse(issuer) else {
            return false;
        };
        let mut clients = self.0.iter();
        let client = clients.find(|(known, _)| *known == issuer.as_str());
        if !client.is_some_and(|(_, client)| client.servers.iter().any(|own| own == server)) {
            return false;
        }
        let token = discovery.at("authorizationServerMetadata");
        let token = token.at("token_endpoint").as_str().and_then(origin);
        token.as_deref() != Some(server) || issuer.origin().ascii_serialization() == server
    }

    /// Whether one can supply the client for a server with these credentials: one of its
    /// authorization server once discovery found that, and until then any that lists the server.
    pub fn apply(&self, material: &Value, endpoint: Option<&str>) -> bool {
        let Some(server) = endpoint.and_then(origin) else {
            return false;
        };
        let discovery = material.at("oauth").at("discoveryState");
        if discovery.at("authorizationServerUrl").is_truthy() {
            return self.matches(discovery, &server);
        }
        self.lists(endpoint)
    }

    /// Whether any of them lists the server.
    pub fn lists(&self, endpoint: Option<&str>) -> bool {
        let Some(server) = endpoint.and_then(origin) else {
            return false;
        };
        let mut clients = self.0.iter();
        clients.any(|(_, client)| client.servers.contains(&server))
    }

    fn shown(&self, from_environment: bool) -> Value {
        let clients = self.0.iter().map(|(issuer, client)| {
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
}

/// The administrators' copy.
struct Saved {
    ciphertext: String,
    clients: Clients,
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
    }))
}

/// The clients in use: those that administrators saved, or else the environment's.
pub async fn load(call: &Call) -> Result<Clients, Error> {
    let saved = saved(call).await?.map(|saved| saved.clients);
    Ok(saved.unwrap_or_else(|| call.services.site.default_clients.clone()))
}

fn has_own(call: &Call) -> bool {
    !call.services.site.default_clients.0.is_empty()
}

pub async fn list(call: &Call) -> Result<Value, Error> {
    require_admin(call).await?;
    let saved = saved(call).await?;
    let from_environment = saved.is_none() && has_own(call);
    let clients = saved.map(|saved| saved.clients).unwrap_or_default();
    Ok(clients.shown(from_environment))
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
    Ok(clients.shown(is_empty && has_own(call)))
}
