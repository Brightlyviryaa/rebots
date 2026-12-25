//! The procedures ported so far, one module for each part of the contract.

mod availability;
mod boards;
mod bots;
mod calendar;
mod collections;
mod devices;
mod memory;
mod organizations;
mod pins;
mod scratchpad;
mod site;
mod spending_limit;
mod usage;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::trim;
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;

use crate::auth::session::Actor;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler};

const ICON_COLORS: [&str; 10] = [
    "blue", "indigo", "purple", "pink", "red", "orange", "yellow", "green", "teal", "gray",
];

pub fn all() -> impl Iterator<Item = (&'static str, Handler)> {
    availability::PROCEDURES
        .into_iter()
        .chain(boards::PROCEDURES)
        .chain(bots::PROCEDURES)
        .chain(calendar::PROCEDURES)
        .chain(collections::PROCEDURES)
        .chain(devices::PROCEDURES)
        .chain(memory::PROCEDURES)
        .chain(organizations::PROCEDURES)
        .chain(pins::PROCEDURES)
        .chain(scratchpad::PROCEDURES)
        .chain(site::PROCEDURES)
        .chain(spending_limit::PROCEDURES)
        .chain(usage::PROCEDURES)
}

/// Refuses an actor who has left the Space since their session was read.
async fn member(call: &Call) -> Result<(), Error> {
    let Actor { user_id, space_id } = &call.actor;
    let sql = r#"SELECT 1 FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2"#;
    match call.db.first(sql, &[space_id, user_id]).await? {
        Some(_) => Ok(()),
        None => Err(ClientError::new(Kind::Forbidden, "Not a member of this Space").into()),
    }
}

/// Whether the member owns the Space.
pub async fn space_owner(call: &Call) -> Result<bool, Error> {
    owns_space(&call.db, &call.actor).await
}

pub async fn owns_space(db: &impl Queries, actor: &Actor) -> Result<bool, Error> {
    let Actor { user_id, space_id } = actor;
    let sql = r#"SELECT "role" FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2"#;
    let row = db.first(sql, &[space_id, user_id]).await?;
    let role: Option<String> = row.map(|row| row.try_get(0)).transpose()?;
    Ok(role.is_some_and(|roles| roles.split(',').any(|role| trim(role) == "owner")))
}

/// A colour this release still knows.
fn icon_color(row: &Row, index: usize) -> Result<Value, Error> {
    let color: Option<String> = row.try_get(index)?;
    Ok(color
        .filter(|color| ICON_COLORS.contains(&color.as_str()))
        .into())
}

fn moment(row: &Row, index: usize) -> Result<Value, Error> {
    let at: Option<Timestamp> = row.try_get(index)?;
    Ok(at.map(Timestamp::iso).into())
}

fn text(row: &Row, index: usize) -> Result<Value, Error> {
    Ok(row.try_get::<_, Option<String>>(index)?.into())
}

fn ok() -> Value {
    let ok: Object = [("ok", true)].into_iter().collect();
    ok.into()
}
