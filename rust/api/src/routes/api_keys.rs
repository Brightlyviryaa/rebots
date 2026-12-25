//! What scripts and other apps use to reach a person's bots. Mirrors
//! `apps/api/src/bot-access/api-key-routes.ts` and the making half of
//! `packages/auth/src/api-keys.ts`.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::random;
use rakazo_db::Row;
use rakazo_db::lease::{Lease, LeaseError};
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::{Name, Param, Timestamp};
use sha2::{Digest, Sha256};
use url::Url;

use super::{given, moment, ok, text};
use crate::auth::confirmation;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 6] = procedures![
    "apiKeys/create" => create,
    "apiKeys/list" => list,
    "apiKeys/revoke" => revoke,
    "apiKeys/settingsPage" => settings_page,
    "mcpClients/disconnect" => disconnect,
    "mcpClients/list" => clients,
];

const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
const LETTERS_AND_DIGITS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
/// Marks a key in logs and secret scanners.
const PREFIX: &str = "rkz_";
/// As much of a key as its owner sees again.
const START: usize = 6;
/// How long, in milliseconds, a key's requests are counted together.
const RATE_WINDOW: i32 = 60_000;
/// What an app may do through a connection its owner approved.
const MCP_SCOPE: &str = "mcp:use";

fn changed(call: &Call) {
    let scope = format!("preferences:{}", call.actor.user_id);
    call.services.signals.space_changed(&scope, "preferences");
}

const KEY: &str = r#""id", coalesce("name", ''), "start", "createdAt", "lastRequest""#;

fn key(row: &Row) -> Result<Object, Error> {
    let key = [
        ("id", text(row, 0)?),
        ("name", text(row, 1)?),
        ("start", text(row, 2)?),
        ("createdAt", moment(row, 3)?),
        ("lastUsedAt", moment(row, 4)?),
    ];
    Ok(key.into_iter().collect())
}

/// Older apps open the page this names.
async fn settings_page(call: Call, _: Value) -> Result<Value, Error> {
    let url = call.services.site.page("/account/api-keys");
    let page: Object = [("url", Value::from(url))].into_iter().collect();
    Ok(page.into())
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    let sql = format!(
        r#"SELECT {KEY} FROM "api_keys" WHERE "referenceId" = $1 ORDER BY "createdAt" DESC"#
    );
    let rows = call.db.rows(&sql, &[&call.actor.user_id]).await?;
    let keys = rows.iter().map(|row| Ok(key(row)?.into()));
    Ok(Value::Array(keys.collect::<Result<_, Error>>()?))
}

/// Stores a key, unless its account has as many as it may.
async fn insert(call: &Call, name: &str, secret: &str) -> Result<Object, Error> {
    let user = &call.actor.user_id;
    let limits = &call.services.site.api_keys;
    let tx = call.db.begin(Options::default()).await?;
    let sql = r#"SELECT count(*) >= $2 FROM "api_keys" WHERE "referenceId" = $1"#;
    let row = tx.first(sql, &[user, &limits.per_account]).await?;
    if row.ok_or(Error::Missing)?.try_get(0)? {
        let message = "Delete a key before adding another";
        return Err(ClientError::new(Kind::Conflict, message).into());
    }
    let sql = format!(
        r#"INSERT INTO "api_keys" ("id", "name", "start", "referenceId", "prefix", "key", "enabled",
            "rateLimitEnabled", "rateLimitTimeWindow", "rateLimitMax", "requestCount", "metadata", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, true, true, $7, $8, 0, 'null', $9, $9) RETURNING {KEY}"#
    );
    let params: [&dyn Param; 9] = [
        &random::text(LETTERS_AND_DIGITS, 32)?,
        &Name(name),
        &secret.get(..START),
        user,
        &PREFIX,
        &URL_SAFE_NO_PAD.encode(Sha256::digest(secret.as_bytes())),
        &RATE_WINDOW,
        &limits.requests_per_minute,
        &Timestamp::now(),
    ];
    let row = tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
    let key = key(&row)?;
    tx.commit().await?;
    Ok(key)
}

/// Makes a key, which only this answer shows. It outlives the sign-in that asks for it, so the
/// person proves it's them first.
async fn create(call: Call, input: Value) -> Result<Value, Error> {
    confirmation::require(&call).await?;
    // Two requests at once could both find room for the last key.
    let name = format!("api-key-create:{}", call.actor.user_id);
    let ttl = Duration::from_secs(60);
    let lease = Lease::take(&call.db, &call.services.log, &name, ttl, None).await;
    let lease = lease.map_err(|error| match error {
        LeaseError::Held(_) => {
            let message = "Another key is being created. Try again shortly.";
            Error::from(ClientError::new(Kind::Conflict, message))
        }
        LeaseError::Database(error) => Error::from(error),
        LeaseError::Lost(_) => Error::Other(Box::new(error.into())),
    })?;
    let secret = format!("{PREFIX}{}", random::text(LETTERS, 64)?);
    let made = insert(&call, given(&input, "name"), &secret).await;
    lease.release().await;
    let mut made = made?;
    changed(&call);
    made.insert("key", secret);
    Ok(made.into())
}

async fn revoke(call: Call, input: Value) -> Result<Value, Error> {
    let sql = r#"DELETE FROM "api_keys" WHERE "id" = $1 AND "referenceId" = $2"#;
    let revoked = call
        .db
        .execute(sql, &[&given(&input, "id"), &call.actor.user_id])
        .await?;
    if revoked == 0 {
        return Err(ClientError::new(Kind::NotFound, "Not Found").into());
    }
    changed(&call);
    Ok(ok())
}

/// An app by where it sends people back to: its host, or the scheme that opens it.
fn label(redirect: &str) -> Value {
    let Ok(url) = Url::parse(redirect) else {
        return Value::Null;
    };
    let host = url.host_str().filter(|host| !host.is_empty());
    let label = match (host, url.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_owned(),
        (None, _) => url.scheme().to_owned(),
    };
    label.into()
}

/// The apps the person let use their bots, the latest approved first.
async fn clients(call: Call, _: Value) -> Result<Value, Error> {
    let sql = r#"SELECT consent."clientId", coalesce(client."redirectUris"[1], '') FROM (
            SELECT DISTINCT ON ("clientId") "clientId", "updatedAt" FROM "oauthConsent"
            WHERE "userId" = $1 AND $2 = ANY("scopes") ORDER BY "clientId", "updatedAt" DESC
        ) AS consent JOIN "oauthClient" AS client ON client."clientId" = consent."clientId"
        ORDER BY consent."updatedAt" DESC"#;
    let rows = call
        .db
        .rows(sql, &[&call.actor.user_id, &MCP_SCOPE])
        .await?;
    let clients = rows.iter().map(|row| {
        let client = [("id", text(row, 0)?), ("label", label(row.try_get(1)?))];
        Ok(client.into_iter().collect::<Object>().into())
    });
    Ok(Value::Array(clients.collect::<Result<_, Error>>()?))
}

/// Takes the app's access back. Its tokens go too, so they stay revoked if it is approved again.
async fn disconnect(call: Call, input: Value) -> Result<Value, Error> {
    let params: [&dyn Param; 2] = [&call.actor.user_id, &given(&input, "id")];
    let tx = call.db.begin(Options::default()).await?;
    let sql = r#"DELETE FROM "oauthConsent" WHERE "userId" = $1 AND "clientId" = $2"#;
    if tx.execute(sql, &params).await? == 0 {
        let message = "MCP client connection not found";
        return Err(ClientError::new(Kind::NotFound, message).into());
    }
    for table in ["oauthRefreshToken", "oauthAccessToken"] {
        let sql = format!(r#"DELETE FROM "{table}" WHERE "userId" = $1 AND "clientId" = $2"#);
        tx.execute(&sql, &params).await?;
    }
    tx.commit().await?;
    changed(&call);
    Ok(ok())
}
