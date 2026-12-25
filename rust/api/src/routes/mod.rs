//! The procedures ported so far, one module for each part of the contract.

mod availability;
mod collections;
mod pins;
mod spending_limit;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::query::Queries;

use crate::auth::session::Actor;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler};

const ICON_COLORS: [&str; 10] = [
    "blue", "indigo", "purple", "pink", "red", "orange", "yellow", "green", "teal", "gray",
];

pub fn all() -> impl Iterator<Item = (&'static str, Handler)> {
    availability::PROCEDURES
        .into_iter()
        .chain(collections::PROCEDURES)
        .chain(pins::PROCEDURES)
        .chain(spending_limit::PROCEDURES)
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

/// A colour this release still knows.
fn icon_color(row: &Row, index: usize) -> Result<Value, Error> {
    let color: Option<String> = row.try_get(index)?;
    Ok(color
        .filter(|color| ICON_COLORS.contains(&color.as_str()))
        .into())
}

fn ok() -> Value {
    let ok: Object = [("ok", true)].into_iter().collect();
    ok.into()
}
