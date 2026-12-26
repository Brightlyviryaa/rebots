//! What members see of how a tool server is signed in to, never a credential. Mirrors `summarize`
//! in `packages/adapters/src/mcp/oauth/mcp-oauth-material.ts` and `reusableClient` in
//! `mcp-oauth-reuse.ts` beside it.

use std::collections::{HashMap, HashSet};

use futures_util::future::try_join_all;
use rakazo_contract::value::Value;
use rakazo_core::js::parse_json;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::default_clients::{self, Clients};
use super::{Server, server_in};
use crate::integrations::presets::google_servers;
use crate::organizations::item_in;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// The only authorization server whose clients serve further servers of a member.
const GOOGLE: &str = "https://accounts.google.com/";

/// Holds for a secret that a server the member uses here keeps: their own, or their
/// organization's. The parameters are the Space and the member.
pub fn secret_in(secret: &str) -> String {
    format!(
        r#"(({secret}."userId" = $2 AND ({secret}."spaceId" = $1 OR {secret}."spaceId" IS NULL)) OR {})"#,
        item_in(secret, "$1", "$2")
    )
}

/// What these secrets hold. One that cannot be read holds nothing.
pub async fn materials(call: &Call, secrets: &[String]) -> Result<HashMap<String, Value>, Error> {
    if secrets.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = format!(
        r#"SELECT secret."id", secret."ciphertext" FROM "secrets" AS secret WHERE secret."id" = ANY($3) AND {}"#,
        secret_in("secret")
    );
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let params: [&dyn Param; 3] = [space, user, &secrets];
    let rows = call.db.rows(&sql, &params).await?;
    let opened = rows.iter().map(async |row| {
        let (id, stored): (String, &str) = (row.try_get(0)?, row.try_get(1)?);
        let opened = call.services.sealer.open(stored, &id).await;
        let material = opened.ok().and_then(|text| parse_json(&text).ok());
        let material = material.map(|material: serde_json::Value| Value::from(material));
        Ok((id, material.unwrap_or(Value::Undefined)))
    });
    try_join_all(opened).await.map(HashMap::from_iter)
}

fn holds(entries: &Value) -> bool {
    match entries {
        Value::Object(entries) => !entries.is_empty(),
        Value::Array(entries) => !entries.is_empty(),
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Unused,
    Connected,
    Reconnect,
}

pub struct SignIn {
    pub status: Status,
    /// The client registered beforehand, and the authorization server it is for.
    pub client: Value,
    pub authorization_server: Value,
    /// Whether anything is kept but the count of ended sign-ins.
    pub credential: bool,
    pub bearer: bool,
    pub headers: bool,
    /// Whether a client this server or the member already has serves it, so that none has to be
    /// entered.
    pub default_client: bool,
}

fn or_null(value: &Value) -> Value {
    match value {
        Value::Undefined => Value::Null,
        value => value.clone(),
    }
}

impl SignIn {
    pub fn of(material: &Value, defaults: &Clients, endpoint: Option<&str>) -> Self {
        let (client, oauth) = (material.at("oauthClient"), material.at("oauth"));
        let status = if oauth.at("tokens").is_truthy() {
            Status::Connected
        } else if oauth.is_truthy() {
            Status::Reconnect
        } else {
            Status::Unused
        };
        let bound = client.at("authorization_server");
        let found = oauth.at("discoveryState").at("authorizationServerUrl");
        let bearer = material.at("secret").is_truthy();
        let headers = material.at("headers").as_object();
        let kept = ["args", "env", "files", "headers"];
        Self {
            status,
            client: or_null(client.at("client_id")),
            authorization_server: or_null(if bound.is_nullish() { found } else { bound }),
            credential: bearer
                || kept.iter().any(|name| holds(material.at(name)))
                || client.is_truthy()
                || oauth.is_truthy(),
            bearer,
            headers: headers.is_some_and(|headers| headers.values().any(Value::is_truthy)),
            default_client: defaults.apply(material, endpoint),
        }
    }

    /// The same for one server of the member, which another server's client may also serve.
    pub async fn of_server(call: &Call, server: &Server) -> Result<Self, Error> {
        let secret = server.secret.as_slice();
        let materials = materials(call, secret).await?;
        let material = secret.first().and_then(|id| materials.get(id));
        let material = material.unwrap_or(&Value::Undefined);
        let defaults = default_clients::load(call).await?;
        let mut found = Self::of(material, &defaults, server.endpoint.as_deref());
        if server.account_of.is_none()
            && !found.default_client
            && can_reuse(call, server, material, &defaults).await?
        {
            found.default_client = true;
        }
        Ok(found)
    }
}

/// Whether the client of another of the member's Google servers serves this one as well.
async fn can_reuse(
    call: &Call,
    server: &Server,
    material: &Value,
    defaults: &Clients,
) -> Result<bool, Error> {
    let oauth = material.at("oauth");
    let has_own = [
        material.at("oauthClient"),
        oauth.at("tokens"),
        oauth.at("clientInformation"),
        material.at("secret"),
    ]
    .iter()
    .any(|own| own.is_truthy())
        || holds(material.at("headers"));
    let google = google_servers();
    let endpoint = server.endpoint.as_ref();
    let Some(endpoint) = endpoint.filter(|endpoint| google.contains(endpoint)) else {
        return Ok(false);
    };
    let is_own = server.user.as_ref() == Some(&call.actor.user_id) && server.organization.is_none();
    if !is_own || has_own || defaults.lists(Some(endpoint.as_str())) {
        return Ok(false);
    }
    let sql = format!(
        r#"SELECT item."secretId" FROM "mcp_servers" AS item
            WHERE {} AND item."userId" = $2 AND item."organizationId" IS NULL AND item."enabled"
                AND item."accountOfId" IS NULL AND item."secretId" IS NOT NULL
                AND item."endpoint" = ANY($3) AND item."endpoint" <> $4"#,
        server_in("item")
    );
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let params: [&dyn Param; 4] = [space, user, &google, endpoint];
    let rows = call.db.rows(&sql, &params).await?;
    let secrets = rows.iter().map(|row| Ok(row.try_get(0)?));
    let secrets = secrets.collect::<Result<Vec<String>, Error>>()?;
    let materials = materials(call, &secrets).await?;
    let clients = materials
        .values()
        .map(|material| material.at("oauthClient"));
    Ok(is_one_client(clients.map(|client| {
        (client.at("client_id"), client.at("authorization_server"))
    })))
}

/// Whether exactly one client of Google's is among these. Several may be kept apart on purpose.
pub fn is_one_client<'a>(clients: impl Iterator<Item = (&'a Value, &'a Value)>) -> bool {
    let clients =
        clients.filter(|(client, server)| client.is_truthy() && server.as_str() == Some(GOOGLE));
    let clients: HashSet<_> = clients.filter_map(|(client, _)| client.as_str()).collect();
    clients.len() == 1
}
