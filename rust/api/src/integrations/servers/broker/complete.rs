//! Finishes a sign-in to a tool server.

use std::sync::Arc;

use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};
use rakazo_mcp::failure::wrong_address;
use rakazo_mcp::oauth::exchange::{Exchange, waits_for_grant};
use rakazo_mcp::oauth::material::{Fields, Material, text};
use rakazo_mcp::oauth::sign_in::{Defer, Settings};
use url::Url;

use super::store::sign_in;
use super::{Waiting, gone, kept, oldest, refuse, sweep};
use crate::integrations::permits;
use crate::integrations::servers::address::{network, runs_commands, told};
use crate::integrations::servers::kept::{Snapshot, hold_credentials};
use crate::integrations::servers::{Server, default_clients};
use crate::models::outside::Asker;
use crate::rpc::Call;
use crate::rpc::error::Error;

pub struct Completed {
    pub server: String,
    pub revision: i32,
    pub bot: Option<String>,
    pub card: Option<serde_json::Value>,
}

/// Whether two addresses are one.
fn is_same(one: &str, other: &str) -> bool {
    match (Url::parse(one), Url::parse(other)) {
        (Ok(one), Ok(other)) => one == other,
        _ => false,
    }
}

pub async fn complete(
    call: &Call,
    session: &str,
    state: &str,
    code: &str,
) -> Result<Completed, Error> {
    let (services, actor) = (&call.services, &call.actor);
    sweep(services).await?;
    if state != session {
        return Err(gone());
    }
    let sql = r#"SELECT "serverId", "endpoint", "redirectUri", "oauthCiphertext", "botId" FROM "mcp_oauth_sessions"
        WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 AND "createdAt" >= $4"#;
    let since = oldest();
    let params: [&dyn Param; 4] = [&session, &actor.space_id, &actor.user_id, &since];
    let row = call.db.first(sql, &params).await?.ok_or_else(gone)?;
    let (id, address): (String, String) = (row.try_get(0)?, row.try_get(1)?);
    let server = Server::here(&call.db, actor, &id).await?;
    let server = server.filter(|server| server.enabled).ok_or_else(gone)?;
    if server.is_local() && runs_commands(services) {
        return Err(Error::Elsewhere);
    }
    let Waiting { material, card } = Waiting::read(call, session.to_owned(), row.try_get(3)?).await;
    let is_command = server.endpoint.as_ref().is_none_or(String::is_empty);
    let bound = material.client();
    let bound = bound.and_then(|client| text(client, "authorization_server"));
    // A command's sign-in began at its authorization server. One that began anywhere else was for
    // an address that the server had before.
    let began_there = bound
        .or(material.issuer())
        .is_some_and(|issuer| is_same(issuer, &address));
    if is_command && !began_there {
        return Err(gone());
    }
    let generation = material.generation();
    let network = network(&Asker::of(call));
    let defaults = Arc::new(default_clients::load(call).await?);
    // What it learns is kept while the server has the address where this began.
    let settings = Settings {
        redirect: Some(row.try_get(2)?),
        state: Some(session.to_owned()),
        allow_private: network.allow_private,
        defaults: defaults.clone(),
        endpoint: server.endpoint.is_some().then(|| address.clone()),
        defer: Defer::BeforeGrant,
        ..Settings::default()
    };
    let sign_in = sign_in(call, &id, material, settings);
    permits::assert_server_by_id(&call.db, actor, &id).await?;
    // The code counts once, also where it fails.
    let sql =
        r#"DELETE FROM "mcp_oauth_sessions" WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3"#;
    let params: [&dyn Param; 3] = [&session, &actor.space_id, &actor.user_id];
    if call.db.execute(sql, &params).await? != 1 {
        return Err(gone());
    }
    // The secret of the client goes along, so it has to go where the client is for now.
    let now = Server::here(&call.db, actor, &id).await?.ok_or_else(gone)?;
    let stored = kept(call, &now).await?;
    sign_in.adopts(stored.client());
    sign_in.completes(waits_for_grant(&stored, sign_in.registered().as_ref()));
    let client = sign_in.client().map_err(told)?;
    let client = client.map(|client| ("clientInformation".to_owned(), client.into()));
    let own = Material {
        oauth: Some(client.into_iter().collect::<Fields>()),
        ..Material::default()
    };
    let target = Url::parse(&address).map_err(|_| wrong_address())?;
    let exchange = Exchange::new(&target, &own, defaults.secrets(), network, true);
    let exchange = exchange.map_err(told)?;
    let done = match is_command {
        true => exchange.at_issuer(&sign_in, &address, Some(code)).await,
        false => exchange.finish(&sign_in, code).await,
    };
    if let Err(failure) = done {
        let message = "Could not complete MCP OAuth";
        return Err(told(exchange.explained(&sign_in, failure, message)));
    }
    let has_tokens = sign_in.tokens().await.is_some();
    // Whoever ended the sign-in or moved the server meanwhile is not undone. The revision rises
    // together with this check, so that sessions with the server begin anew.
    let tx = call.db.begin_renewal().await?;
    // What allows the server comes first, as saving a policy can wait for a change of the server
    // that waits for its credentials.
    permits::allow_signed_in(&tx, actor, &call.caller, &id).await?;
    hold_credentials(&tx, &id).await?;
    let at = (!is_command).then_some(address.as_str());
    let snapshot = Snapshot::read(&tx, actor, &id, Some(at)).await?;
    if snapshot.material(call).await.generation() != generation {
        return Err(gone());
    }
    if !has_tokens {
        return Err(refuse("MCP OAuth authorization failed"));
    }
    let sql = r#"UPDATE "mcp_servers" SET "revision" = "revision" + 1, "updatedAt" = $2 WHERE "id" = $1
        RETURNING "revision""#;
    let row_now = tx.first(sql, &[&id, &Timestamp::now()]).await?;
    let revision = row_now.ok_or(Error::Missing)?.try_get(0)?;
    tx.commit().await?;
    Ok(Completed {
        server: id,
        revision,
        bot: row.try_get(4)?,
        card,
    })
}
