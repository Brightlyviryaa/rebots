//! What members see of how a tool server is signed in to, never a credential. Mirrors `summarize`
//! in `packages/adapters/src/mcp/oauth/mcp-oauth-material.ts` and `reusableClient` in
//! `mcp-oauth-reuse.ts` beside it.

use std::collections::{HashMap, HashSet};

use futures_util::future::try_join_all;
use rakazo_contract::value::Value;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;
use rakazo_mcp::oauth::issuers::GOOGLE;
use rakazo_mcp::oauth::material::{Fields, Material, is_given, object, text};

use super::default_clients::{self, Clients};
use super::{Server, server_in};
use crate::integrations::presets::google_servers;
use crate::organizations::item_in;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Holds for a secret that a server the member uses here keeps: their own, or their
/// organization's. The parameters are the Space and the member.
pub fn secret_in(secret: &str) -> String {
    format!(
        r#"(({secret}."userId" = $2 AND ({secret}."spaceId" = $1 OR {secret}."spaceId" IS NULL)) OR {})"#,
        item_in(secret, "$1", "$2")
    )
}

/// What these secrets hold. One that cannot be read holds nothing.
pub async fn materials(
    call: &Call,
    secrets: &[String],
) -> Result<HashMap<String, Material>, Error> {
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
        let material = opened.map(|text| Material::read(&text));
        Ok((id, material.unwrap_or_default()))
    });
    try_join_all(opened).await.map(HashMap::from_iter)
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

/// A client's part, or null.
fn part(client: Option<&Fields>, name: &str) -> Value {
    let part = client.and_then(|client| client.get(name));
    part.map_or(Value::Null, |part| Value::from(part.clone()))
}

/// Whether requests carry a header of the server's own.
pub fn has_headers(material: &Material) -> bool {
    let headers = object(&material.fields, "headers");
    headers.is_some_and(|headers| headers.values().any(|value| is_given(Some(value))))
}

impl SignIn {
    pub fn of(material: &Material, defaults: &Clients, endpoint: Option<&str>) -> Self {
        let status = if material.tokens().is_some() {
            Status::Connected
        } else if material.oauth.is_some() {
            Status::Reconnect
        } else {
            Status::Unused
        };
        let client = material.client();
        Self {
            status,
            client: part(client, "client_id"),
            authorization_server: match part(client, "authorization_server") {
                Value::Null => part(material.discovery(), "authorizationServerUrl"),
                bound => bound,
            },
            credential: material.holds_credential(),
            bearer: is_given(material.fields.get("secret")),
            headers: has_headers(material),
            default_client: defaults.apply(material, endpoint),
        }
    }

    /// The same for one server of the member, which another server's client may also serve.
    pub async fn of_server(call: &Call, server: &Server) -> Result<Self, Error> {
        let secret = server.secret.as_slice();
        let materials = materials(call, secret).await?;
        let material = secret.first().and_then(|id| materials.get(id));
        let material = &material.cloned().unwrap_or_default();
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

/// Whether the server is signed in to with a client or a credential of its own.
fn has_own(material: &Material) -> bool {
    let headers = object(&material.fields, "headers");
    material.client().is_some()
        || material.tokens().is_some()
        || material.registered().is_some()
        || is_given(material.fields.get("secret"))
        || headers.is_some_and(|headers| !headers.is_empty())
}

/// Whether the client of another of the member's Google servers serves this one as well.
async fn can_reuse(
    call: &Call,
    server: &Server,
    material: &Material,
    defaults: &Clients,
) -> Result<bool, Error> {
    let has_own = has_own(material);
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
    let clients = materials.values().filter_map(Material::client);
    Ok(is_one_client(clients.filter_map(|client| {
        let server = text(client, "authorization_server")?;
        Some((text(client, "client_id")?, server))
    })))
}

/// Whether exactly one client of Google's is among these. Several may be kept apart on purpose.
pub fn is_one_client<'a>(clients: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    let clients = clients.filter(|(client, server)| !client.is_empty() && *server == GOOGLE);
    let clients: HashSet<_> = clients.map(|(client, _)| client).collect();
    clients.len() == 1
}
