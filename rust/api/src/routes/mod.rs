//! The procedures ported so far, one module for each part of the contract.

mod account;
mod api_keys;
mod approvals;
mod artifacts;
pub mod availability;
mod billing;
mod boards;
mod bootstrap;
mod bots;
mod calendar;
pub mod collections;
mod devices;
mod external_conversations;
mod groups;
mod integrations;
mod links;
mod mail;
mod me;
mod memory;
mod messaging;
mod models;
pub mod native_device;
mod onboarding;
mod organization_models;
mod organizations;
mod page_reviews;
mod pages;
mod pins;
mod routines;
mod runs;
mod scratchpad;
mod search;
pub mod sections;
mod server;
mod site;
mod skills;
mod spaces;
mod spending_limit;
mod threads;
mod usage;
mod vault;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::Timestamp;

use crate::auth::session::Actor;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler};
use crate::spaces::is_owner;

const ICON_COLORS: [&str; 10] = [
    "blue", "indigo", "purple", "pink", "red", "orange", "yellow", "green", "teal", "gray",
];

pub fn all() -> impl Iterator<Item = (&'static str, Handler)> {
    account::PROCEDURES
        .into_iter()
        .chain(api_keys::PROCEDURES)
        .chain(approvals::PROCEDURES)
        .chain(artifacts::PROCEDURES)
        .chain(availability::PROCEDURES)
        .chain(billing::PROCEDURES)
        .chain(boards::PROCEDURES)
        .chain(bots::all())
        .chain(calendar::PROCEDURES)
        .chain(collections::PROCEDURES)
        .chain(devices::PROCEDURES)
        .chain(external_conversations::PROCEDURES)
        .chain(groups::PROCEDURES)
        .chain(integrations::all())
        .chain(mail::PROCEDURES)
        .chain(me::PROCEDURES)
        .chain(memory::PROCEDURES)
        .chain(messaging::all())
        .chain(models::PROCEDURES)
        .chain(native_device::PROCEDURES)
        .chain(onboarding::PROCEDURES)
        .chain(organization_models::PROCEDURES)
        .chain(organizations::PROCEDURES)
        .chain(page_reviews::PROCEDURES)
        .chain(pages::PROCEDURES)
        .chain(pins::PROCEDURES)
        .chain(routines::PROCEDURES)
        .chain(runs::PROCEDURES)
        .chain(bootstrap::PROCEDURES)
        .chain(threads::PROCEDURES)
        .chain(scratchpad::PROCEDURES)
        .chain(links::PROCEDURES)
        .chain(search::PROCEDURES)
        .chain(sections::PROCEDURES)
        .chain(server::PROCEDURES)
        .chain(site::PROCEDURES)
        .chain(skills::PROCEDURES)
        .chain(spaces::PROCEDURES)
        .chain(spending_limit::PROCEDURES)
        .chain(usage::PROCEDURES)
        .chain(vault::PROCEDURES)
        .chain(vault::organization::PROCEDURES)
        .chain(vault::providers::PROCEDURES)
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
    is_owner(&call.db, &call.actor.space_id, &call.actor.user_id).await
}

/// Text the contract says the input has.
pub fn given<'a>(input: &'a Value, name: &str) -> &'a str {
    input.at(name).as_str().unwrap_or_default()
}

/// The texts of a list the contract says holds text.
pub fn texts<'a>(list: &'a Value, part: impl Fn(&'a Value) -> &'a Value) -> Vec<String> {
    let texts = list.as_array().unwrap_or_default().iter();
    let texts = texts.filter_map(|item| part(item).as_str());
    texts.map(str::to_owned).collect()
}

/// The pattern that finds text holding these words as they are.
fn holding(words: &str) -> String {
    let words = words.replace('\\', r"\\");
    let words = words.replace('%', r"\%").replace('_', r"\_");
    format!("%{words}%")
}

/// A colour this release still knows.
fn icon_color(row: &Row, index: usize) -> Result<Value, Error> {
    let color: Option<String> = row.try_get(index)?;
    Ok(color
        .filter(|color| ICON_COLORS.contains(&color.as_str()))
        .into())
}

pub fn moment(row: &Row, index: usize) -> Result<Value, Error> {
    let at: Option<Timestamp> = row.try_get(index)?;
    Ok(at.map(Timestamp::iso).into())
}

pub fn text(row: &Row, index: usize) -> Result<Value, Error> {
    Ok(row.try_get::<_, Option<String>>(index)?.into())
}

pub fn ok() -> Value {
    let ok: Object = [("ok", true)].into_iter().collect();
    ok.into()
}
