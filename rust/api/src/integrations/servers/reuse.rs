//! The client registered for one tool server that serves another of the member's as well: an
//! account takes its server's, and Google's servers share one. Mirrors
//! `packages/adapters/src/mcp/oauth/mcp-oauth-reuse.ts`, and `prepareAccountClient` in
//! `mcp-oauth.ts` beside it.

use std::collections::HashSet;

use rakazo_db::query::{Options, Queries};
use rakazo_db::value::Param;
use rakazo_mcp::oauth::issuers::GOOGLE;
use rakazo_mcp::oauth::material::{Fields, Material, is_given, object, text};
use rakazo_mcp::oauth::refused;
use url::form_urlencoded;

use super::address::told;
use super::default_clients::Clients;
use super::kept::{Sealed, Snapshot, hold_credentials};
use super::sign_in::materials;
use super::{Server, server_in};
use crate::integrations::presets::{google_servers, needs_client};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Holds for a server of the member `$2`'s own in the Space `$1` whose client others may use.
fn lends(item: &str) -> String {
    format!(
        r#"{} AND {item}."userId" = $2 AND {item}."organizationId" IS NULL AND {item}."enabled"
            AND {item}."accountOfId" IS NULL"#,
        server_in(item)
    )
}

/// The client of another server, and which row of which server it was read from.
pub struct Source {
    server: String,
    endpoint: String,
    secret: String,
    client: Fields,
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

/// Without the hint which account to choose, as that is the first account's.
fn without_hint(client: &mut Fields) {
    let Some(params) = text(client, "authorization_params") else {
        return;
    };
    let params = params.strip_prefix('?').unwrap_or(params);
    let params: Vec<_> = form_urlencoded::parse(params.as_bytes())
        .into_owned()
        .collect();
    if !params.iter().any(|(name, _)| name == "login_hint") {
        return;
    }
    let rest = params.iter().filter(|(name, _)| name != "login_hint");
    let rest = form_urlencoded::Serializer::new(String::new())
        .extend_pairs(rest)
        .finish();
    client.shift_remove("authorization_params");
    if !rest.is_empty() {
        client.insert("authorization_params".into(), rest.into());
    }
}

impl Source {
    /// The one that serves this server, which has none of its own.
    pub async fn of(
        call: &Call,
        server: &Server,
        material: &Material,
        defaults: &Clients,
    ) -> Result<Option<Self>, Error> {
        let is_own =
            server.user.as_ref() == Some(&call.actor.user_id) && server.organization.is_none();
        let endpoint = server.endpoint.as_deref();
        let Some(endpoint) = endpoint.filter(|endpoint| !endpoint.is_empty()) else {
            return Ok(None);
        };
        if !is_own || has_own(material) {
            return Ok(None);
        }
        if let Some(parent) = &server.account_of {
            return Self::of_parent(call, parent, endpoint).await;
        }
        let is_googles = google_servers().iter().any(|google| google == endpoint);
        if !is_googles || defaults.lists(Some(endpoint)) {
            return Ok(None);
        }
        Self::of_googles(call, endpoint).await
    }

    async fn of_parent(call: &Call, parent: &str, endpoint: &str) -> Result<Option<Self>, Error> {
        let sql = format!(
            r#"SELECT item."secretId" FROM "mcp_servers" AS item WHERE {} AND item."id" = $3 AND item."endpoint" = $4"#,
            lends("item")
        );
        let (space, user) = (&call.actor.space_id, &call.actor.user_id);
        let params: [&dyn Param; 4] = [space, user, &parent, &endpoint];
        let row = call.db.first(&sql, &params).await?;
        let secret: Option<String> = row.map(|row| row.try_get(0)).transpose()?.flatten();
        let Some(secret) = secret.filter(|_| needs_client(Some(endpoint))) else {
            return Ok(None);
        };
        let held = materials(call, std::slice::from_ref(&secret)).await?;
        let client = held.get(&secret).and_then(Material::client);
        let client = client.filter(|client| {
            text(client, "client_id").is_some() && text(client, "authorization_server").is_some()
        });
        let Some(mut client) = client.cloned() else {
            return Ok(None);
        };
        without_hint(&mut client);
        Ok(Some(Self {
            server: parent.to_owned(),
            endpoint: endpoint.to_owned(),
            secret,
            client,
        }))
    }

    /// Google's servers take the same client. With several, the member may keep them apart on
    /// purpose, so that none is taken.
    async fn of_googles(call: &Call, endpoint: &str) -> Result<Option<Self>, Error> {
        let sql = format!(
            r#"SELECT item."id", item."endpoint", item."secretId" FROM "mcp_servers" AS item
                WHERE {} AND item."secretId" IS NOT NULL AND item."endpoint" = ANY($3) AND item."endpoint" <> $4
                ORDER BY item."updatedAt" DESC"#,
            lends("item")
        );
        let (space, user) = (&call.actor.space_id, &call.actor.user_id);
        let params: [&dyn Param; 4] = [space, user, &google_servers(), &endpoint];
        let rows = call.db.rows(&sql, &params).await?;
        let secrets = rows.iter().map(|row| Ok(row.try_get(2)?));
        let secrets = secrets.collect::<Result<Vec<String>, Error>>()?;
        let held = materials(call, &secrets).await?;
        let mut found = None;
        let mut known = HashSet::new();
        for (row, secret) in rows.iter().zip(secrets) {
            let Some(client) = held.get(&secret).and_then(Material::client) else {
                continue;
            };
            let id = text(client, "client_id");
            let Some(id) = id.filter(|_| text(client, "authorization_server") == Some(GOOGLE))
            else {
                continue;
            };
            if known.insert(id) && known.len() > 1 {
                return Ok(None);
            }
            if found.is_none() {
                // Scopes, further parameters and tokens are the other service's.
                let parts = ["client_id", "client_secret", "authorization_server"];
                let parts = parts.into_iter();
                let parts = parts.filter_map(|name| Some((name.into(), client.get(name)?.clone())));
                found = Some(Self {
                    server: row.try_get(0)?,
                    endpoint: row.try_get(1)?,
                    secret,
                    client: parts.collect(),
                });
            }
        }
        Ok(found)
    }

    /// Keeps the client for this server, unless it got one meanwhile. Answers what is kept now, and
    /// the server's revision.
    pub async fn give(
        self,
        call: &Call,
        server: &Server,
    ) -> Result<Option<(Material, i32)>, Error> {
        let actor = &call.actor;
        let at = Some(server.endpoint.as_deref());
        let before = Snapshot::read(&call.db, actor, &server.id, at).await?;
        let mut material = before.material(call).await;
        if has_own(&material) {
            return Ok(None);
        }
        // What an attempt without a client found may not fit this one.
        if material.oauth.take().is_some() {
            material.set_generation(material.generation() + 1);
        }
        let client = self.client;
        material.fields.insert("oauthClient".into(), client.into());
        let next = Sealed::new(call, &material).await?;
        let tx = call.db.begin(Options::default()).await?;
        let mut ids = [&self.server, &server.id];
        ids.sort_unstable();
        for id in ids {
            hold_credentials(&tx, id).await?;
        }
        let sql = format!(
            r#"SELECT 1 FROM "mcp_servers" AS item WHERE {} AND item."id" = $3 AND item."endpoint" = $4 AND item."secretId" = $5"#,
            lends("item")
        );
        let (space, user) = (&actor.space_id, &actor.user_id);
        let params: [&dyn Param; 5] = [space, user, &self.server, &self.endpoint, &self.secret];
        let lends = tx.first(&sql, &params).await?.is_some();
        let sql = r#"SELECT 1 FROM "mcp_servers" WHERE "id" = $1 AND "userId" = $2 AND "enabled"
            AND "accountOfId" IS NOT DISTINCT FROM $3 AND "organizationId" IS NULL AND "revision" = $4"#;
        let params: [&dyn Param; 4] = [&server.id, user, &server.account_of, &server.revision];
        let takes = tx.first(sql, &params).await?.is_some();
        let revision = match lends && takes {
            true => {
                before
                    .replace(&tx, actor, &server.id, Some(&next), true)
                    .await?
            }
            false => None,
        };
        let Some(revision) = revision else {
            let message = "The account changed. Try signing in again.";
            return Err(told(refused(message)));
        };
        tx.commit().await?;
        Ok(Some((material, revision)))
    }
}
