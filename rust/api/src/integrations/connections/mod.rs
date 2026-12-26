//! Apps that members and their organizations connected through a provider. Mirrors
//! `apps/api/src/routes/connections.ts` and `connection-ownership.ts` in
//! `apps/api/src/integrations`.

mod begin;
pub mod catalog;
mod chat_apps;
mod cleanup;
mod complete;
mod gate;
mod health;
mod hosted;
mod owner;
mod providers;
mod revoke;
mod sync;
mod tools;

use futures_util::future::join_all;
use indexmap::IndexMap;
use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Name, Param, Timestamp};
use serde_json::Map;

pub use begin::{Asked, begin};
pub use catalog::catalog;
pub use chat_apps::ChatApps;
pub use complete::{complete, reconnect};
pub use providers::{Id, Providers};
pub use revoke::revoke;
pub use tools::tools;

use crate::auth::audit::{self, Event};
use crate::auth::session::Actor;
use crate::organizations::{item_in, managed};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// What this server keeps to work with the providers.
pub struct Apps {
    pub providers: Providers,
    chat: ChatApps,
    gate: gate::Gate,
    health: health::Checks,
}

impl Apps {
    /// `pool` is how many connections to the database there are.
    pub fn new(providers: Providers, chat: ChatApps, pool: usize) -> Self {
        Self {
            providers,
            chat,
            gate: gate::Gate::new(pool),
            health: health::Checks::default(),
        }
    }
}

/// What `Saved` reads, of connections named `item`.
const COLUMNS: &str = r#"item."id", item."connectorId", item."provider", item."displayName", item."status", item."createdAt", item."organizationId", item."providerRef", item."metadata", item."updatedAt""#;

/// A connection as it is stored.
#[derive(Clone)]
pub struct Saved {
    pub id: String,
    pub connector: String,
    pub app: String,
    pub name: String,
    pub status: String,
    created: Timestamp,
    pub organization: Option<String>,
    /// Its account or its sign-in at the provider, or the app where neither is known.
    pub account: Option<String>,
    metadata: serde_json::Value,
    updated: Timestamp,
}

impl Saved {
    fn read(row: &Row) -> Result<Self, Error> {
        Ok(Self {
            id: row.try_get(0)?,
            connector: row.try_get(1)?,
            app: row.try_get(2)?,
            name: row.try_get(3)?,
            status: row.try_get(4)?,
            created: row.try_get(5)?,
            organization: row.try_get(6)?,
            account: row.try_get(7)?,
            metadata: row.try_get::<_, Option<_>>(8)?.unwrap_or_default(),
            updated: row.try_get(9)?,
        })
    }

    /// The account it has, where one is known.
    fn own_account(&self) -> Option<&str> {
        let account = self.account.as_deref();
        account.filter(|account| !account.is_empty() && *account != self.app)
    }

    /// For a member who manages this organization's connections.
    fn shown(&self, organization: Option<&str>) -> Object {
        let mut shown: Object = [
            ("id", Value::from(self.id.as_str())),
            ("connectorId", self.connector.as_str().into()),
            ("provider", self.app.as_str().into()),
            ("displayName", self.name.as_str().into()),
            ("status", self.status.as_str().into()),
            ("capabilities", Vec::<Value>::new().into()),
            ("createdAt", self.created.iso().into()),
        ]
        .into_iter()
        .collect();
        if self.organization.is_some() {
            shown.insert("organization", true);
            shown.insert("manageable", self.organization.as_deref() == organization);
        }
        shown
    }
}

/// Holds for a connection `item` that the member's bots use in the Space.
fn usable() -> String {
    let shared = item_in("item", "$1", "$2");
    format!(r#"((item."spaceId" = $1 AND item."userId" = $2) OR {shared})"#)
}

/// The organization whose connections the member manages here, where that is the one expected.
async fn require_organization(
    db: &impl Queries,
    actor: &Actor,
    expected: Option<&str>,
) -> Result<String, Error> {
    let managed = managed(db, actor).await?;
    let managed = managed.filter(|managed| expected.is_none_or(|expected| expected == managed));
    managed.ok_or_else(|| {
        let message = "Only organization owners and admins can manage shared connections.";
        ClientError::new(Kind::Forbidden, message).into()
    })
}

/// A connection that the member may change.
async fn managed_one(db: &impl Queries, actor: &Actor, id: &str) -> Result<Option<Saved>, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "connections" AS item WHERE item."id" = $3 AND {}"#,
        usable()
    );
    let row = db
        .first(&sql, &[&actor.space_id, &actor.user_id, &id])
        .await?;
    let row = row.as_ref().map(Saved::read).transpose()?;
    if let Some(organization) = row.as_ref().and_then(|row| row.organization.as_deref()) {
        require_organization(db, actor, Some(organization)).await?;
    }
    Ok(row)
}

fn name_taken(error: Error) -> Error {
    if !error.is_unique_violation() {
        return error;
    }
    let message = "A connection with this name already exists in the organization.";
    let taken = ClientError::new(Kind::Conflict, message);
    taken.with_code("ORGANIZATION_CONNECTION_NAME_TAKEN").into()
}

/// Whose apps the connector's are is not known here, or it has no credentials.
fn not_set_up(connector: &str) -> Error {
    let message = format!("Connector {connector} is not configured");
    ClientError::new(Kind::BadRequest, message).into()
}

/// A provider without which nothing here can go on.
fn without_provider() -> Error {
    let message = "Integration provider is not configured";
    ClientError::new(Kind::BadRequest, message).into()
}

fn credentials_changed() -> Error {
    let message = "Integration credentials changed; retry.";
    ClientError::new(Kind::Conflict, message).into()
}

/// Has the clients of everyone who sees them read the connections again.
fn announce(call: &Call, organization: Option<&str>) {
    let signals = &call.services.signals;
    match organization {
        Some(organization) => signals.organization_connections_changed(organization),
        None => signals.space_changed(&call.actor.space_id, "integrations"),
    }
}

/// Records that a connection got its account.
async fn connected(call: &Call, procedure: &'static str, id: &str) {
    let mut metadata = Map::new();
    metadata.insert("procedure".into(), procedure.into());
    metadata.insert("kind".into(), "connection".into());
    metadata.insert("connectionId".into(), id.into());
    let event = Event {
        name: "credential.created",
        metadata,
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
}

/// The connections of the member and those the organization shares. A shared one whose account
/// stopped working is shown as failed.
pub async fn list(call: &Call) -> Result<Value, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "connections" AS item WHERE {}"#,
        usable()
    );
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let rows = call.db.rows(&sql, &[space, user]).await?;
    let rows = rows
        .iter()
        .map(Saved::read)
        .collect::<Result<Vec<_>, _>>()?;
    let organization = match rows.iter().any(|row| row.organization.is_some()) {
        true => managed(&call.db, &call.actor).await?,
        false => None,
    };
    let mut shared: IndexMap<&str, Vec<&Saved>> = IndexMap::new();
    for row in &rows {
        let has_account = row.organization.is_some() && row.own_account().is_some();
        if has_account && row.status == "connected" {
            shared.entry(&row.connector).or_default().push(row);
        }
    }
    let mut asked = Vec::new();
    for (connector, rows) in shared {
        asked.push(async move { (connector, health::of(call, connector, &rows).await) });
    }
    let checks: IndexMap<_, _> = join_all(asked).await.into_iter().collect();
    let chat_apps = &call.services.apps.chat;
    let shown = rows.iter().map(|row| {
        let mut shown = row.shown(organization.as_deref());
        if row.organization.is_some() {
            let check = checks.get(row.connector.as_str()).and_then(Option::as_ref);
            let has_ended = check.is_some_and(|check| check.has_ended(row));
            if has_ended && row.status == "connected" {
                shown.insert("status", "error");
            }
            if chat_apps.holds([&row.app]) {
                shown.insert("chatApp", true);
            }
        }
        Value::from(shown)
    });
    Ok(shown.collect::<Vec<_>>().into())
}

pub async fn rename(call: &Call, input: &Value) -> Result<Value, Error> {
    let id = given(input, "connectionId");
    let tx = call.db.begin(Default::default()).await?;
    let row = managed_one(&tx, &call.actor, id).await?;
    let row = row.ok_or(Error::Missing)?;
    let sql = format!(
        r#"UPDATE "connections" AS item SET "displayName" = $2, "updatedAt" = $3 WHERE item."id" = $1 RETURNING {COLUMNS}"#
    );
    let name = Name(given(input, "displayName"));
    let params: [&dyn Param; 3] = [&id, &name, &Timestamp::now()];
    let renamed = tx.first(&sql, &params).await;
    let renamed = renamed.map_err(|error| name_taken(error.into()))?;
    let renamed = Saved::read(&renamed.ok_or(Error::Missing)?)?;
    tx.commit().await?;
    let organization = row.organization.as_deref();
    announce(call, organization);
    Ok(renamed.shown(organization).into())
}

/// Connects an app for the whole organization.
pub async fn begin_shared(call: &Call, asked: Asked<'_>) -> Result<Value, Error> {
    let organization = require_organization(&call.db, &call.actor, None).await?;
    begin(call, asked, Some(&organization), None).await
}
