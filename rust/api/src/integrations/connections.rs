//! Apps that members and their organizations connected through a provider. Mirrors what
//! `apps/api/src/routes/connections.ts` answers without asking one; everything else is still the
//! TypeScript API's.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Name, Param, Timestamp};

use super::offers_apps;
use crate::organizations::{item_in, managed};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// What `shown` reads, of connections named `item`.
const COLUMNS: &str = r#"item."id", item."connectorId", item."provider", item."displayName", item."status", item."createdAt", item."organizationId""#;

/// Holds for a connection `item` that the member's bots use in the Space.
fn usable() -> String {
    let shared = item_in("item", "$1", "$2");
    format!(r#"((item."spaceId" = $1 AND item."userId" = $2) OR {shared})"#)
}

fn shown(row: &Row, organization: Option<&str>) -> Result<Object, Error> {
    let text = |index| Ok::<_, Error>(Value::from(row.try_get::<_, &str>(index)?));
    let mut shown: Object = [
        ("id", text(0)?),
        ("connectorId", text(1)?),
        ("provider", text(2)?),
        ("displayName", text(3)?),
        ("status", text(4)?),
        ("capabilities", Vec::<Value>::new().into()),
        ("createdAt", row.try_get::<_, Timestamp>(5)?.iso().into()),
    ]
    .into_iter()
    .collect();
    let owner: Option<&str> = row.try_get(6)?;
    if owner.is_some() {
        shown.insert("organization", true);
        shown.insert("manageable", owner == organization);
    }
    Ok(shown)
}

/// The member's own connections. Whether a shared one still works, and whether its app is also one
/// to chat in, the TypeScript API finds out.
pub async fn list(call: &Call) -> Result<Value, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "connections" AS item WHERE {}"#,
        usable()
    );
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let mut connections = Vec::new();
    for row in call.db.rows(&sql, &[space, user]).await? {
        if row.try_get::<_, Option<&str>>(6)?.is_some() {
            return Err(Error::Elsewhere);
        }
        connections.push(Value::from(shown(&row, None)?));
    }
    Ok(connections.into())
}

/// The apps that can be connected, or the tools of one: none where no provider is set up.
pub async fn none_offered(call: &Call) -> Result<Value, Error> {
    match offers_apps(call).await? {
        true => Err(Error::Elsewhere),
        false => Ok(Vec::<Value>::new().into()),
    }
}

pub async fn rename(call: &Call, input: &Value) -> Result<Value, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let id = given(input, "connectionId");
    let tx = call.db.begin(Default::default()).await?;
    let sql = format!(
        r#"SELECT item."organizationId" FROM "connections" AS item WHERE item."id" = $3 AND {}"#,
        usable()
    );
    let row = tx.first(&sql, &[space, user, &id]).await?;
    let owner: Option<String> = row.ok_or(Error::Missing)?.try_get(0)?;
    if owner.is_some() && managed(&tx, &call.actor).await? != owner {
        let message = "Only organization owners and admins can manage shared connections.";
        return Err(ClientError::new(Kind::Forbidden, message).into());
    }
    let sql = format!(
        r#"UPDATE "connections" AS item SET "displayName" = $2, "updatedAt" = $3 WHERE item."id" = $1 RETURNING {COLUMNS}"#
    );
    let name = Name(given(input, "displayName"));
    let params: [&dyn Param; 3] = [&id, &name, &Timestamp::now()];
    let row = tx.first(&sql, &params).await.map_err(|error| {
        if !error.is_unique_violation() {
            return error.into();
        }
        let message = "A connection with this name already exists in the organization.";
        let taken = ClientError::new(Kind::Conflict, message);
        Error::from(taken.with_code("ORGANIZATION_CONNECTION_NAME_TAKEN"))
    })?;
    let shown = shown(&row.ok_or(Error::Missing)?, owner.as_deref())?;
    tx.commit().await?;
    let signals = &call.services.signals;
    match owner {
        Some(organization) => signals.organization_connections_changed(&organization),
        None => signals.space_changed(space, "integrations"),
    }
    Ok(shown.into())
}
