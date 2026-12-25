//! The lists a page connects to, as its readers see and change them. Mirrors
//! `apps/api/src/content/page-collections.ts`.

use std::time::Duration;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::json_text;
use rakazo_core::sealed::digest;
use rakazo_db::query::Queries;

use super::sharing::{Owner, refused_outside, source};
use super::{reading, sources};
use crate::auth::session::Actor;
use crate::http::window::WindowCounter;
use crate::organizations::{Role, role};
use crate::routes::collections::records::{Author, archive_in, save_as, shown_in_page};
use crate::routes::collections::{Visible, in_use};
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};

/// For each person and page. A page reads a long list in several batches, again after a change.
const READS: u32 = 600;
const WRITES: u32 = 120;
const WINDOW: Duration = Duration::from_secs(60);

/// How often people read and changed lists through pages.
pub struct PageLists {
    reads: WindowCounter,
    writes: WindowCounter,
}

impl Default for PageLists {
    fn default() -> Self {
        Self {
            reads: WindowCounter::new(WINDOW),
            writes: WindowCounter::new(WINDOW),
        }
    }
}

fn limit(counter: &WindowCounter, most: u32, call: &Call, page: &str) -> Result<(), Error> {
    if counter.count(format!("{}:{page}", call.actor.user_id)) > most {
        let message = "Too many requests. Try again soon.";
        return Err(ClientError::new(Kind::TooManyRequests, message).into());
    }
    Ok(())
}

/// A page's list as one reader may use it, always from the page's current version.
struct Connected {
    /// Reaches the list as the page's owner would.
    owner: Call,
    collection: String,
    list: Visible,
    /// The fields the reader sees.
    fields: Vec<Value>,
    can: Vec<&'static str>,
}

const OPERATIONS: [&str; 3] = ["create", "update", "delete"];

async fn connected(call: &Call, input: &Value, reason: &'static str) -> Result<Connected, Error> {
    let given = |name| input.at(name).as_str().unwrap_or_default();
    let (tx, page) = reading(call, given("pageId"), false).await?;
    let source = source(&tx, &page.id, page.version).await?;
    let can_edit = page.given.as_ref().is_none_or(|given| given.can_edit);
    let sql = r#"SELECT 1 FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2"#;
    let member = tx
        .first(sql, &[&page.space_id, &call.actor.user_id])
        .await?;
    let in_space = page.is_owner() || member.is_some();
    let owner = Owner::from(&page);
    let owner_role = owner.role(&tx).await?;
    tx.commit().await?;
    let contract = &call.services.contract;
    let bindings = sources::collections(contract, &source.unwrap_or_default());
    let binding = bindings.get(given("sourceId")).ok_or(Error::Missing)?;
    let owner_role = role(&owner_role.ok_or(Error::Missing)?);
    let owner_call = Call {
        services: call.services.clone(),
        actor: Actor {
            user_id: owner.viewer().to_owned(),
            space_id: page.space_id.clone(),
        },
        session_id: call.session_id.clone(),
        caller: call.caller.clone(),
        db: call.services.db.system(reason),
    };
    let collection = binding.at("collection").as_str().unwrap_or_default();
    let list = in_use(&owner_call, collection).await?;
    let for_space = list.member_id.is_none();
    if !in_space && for_space && owner_role != Role::Owner {
        return Err(refused_outside());
    }
    // A page made in a private chat changes only its owner's private lists.
    let writable = can_edit && !(owner.private && for_space);
    let allowed = binding.at("allow").as_array().filter(|_| writable);
    let allowed = allowed.unwrap_or_default().iter().filter_map(|allowed| {
        let known = OPERATIONS
            .iter()
            .find(|name| allowed.as_str() == Some(name));
        known.copied()
    });
    Ok(Connected {
        collection: collection.to_owned(),
        fields: shown_fields(&call.services, &list, collection, binding, &bindings),
        can: allowed.collect(),
        owner: owner_call,
        list,
    })
}

/// The fields a page sees. A link names the page's own source for the list it leads to.
fn shown_fields(
    services: &Services,
    list: &Visible,
    collection: &str,
    binding: &Value,
    bindings: &Object,
) -> Vec<Value> {
    let chosen = binding.at("fields").as_array();
    let fields = list.known_fields(services, collection).into_iter();
    let fields = fields.filter(|field| chosen.is_none_or(|chosen| chosen.contains(field.at("id"))));
    let shown = fields.map(|field| {
        let target = field.at("targetCollectionId").as_str();
        let mut leading = bindings
            .iter()
            .filter(|(_, binding)| target.is_some() && binding.at("collection").as_str() == target);
        let source = leading.next().map(|(id, _)| id);
        let known = field.as_object().into_iter().flat_map(Object::iter);
        let known = known.filter(|(name, _)| *name != "targetCollectionId");
        let mut shown: Object = known.map(|(name, it)| (name, it.clone())).collect();
        if let Some(source) = source {
            shown.insert("source", source);
        }
        shown.into()
    });
    shown.collect()
}

/// A record with only the values the page sees.
fn shown_record(record: Object, fields: &[Value]) -> Object {
    let shown = record.into_iter().map(|(name, value)| match value {
        Value::Object(values) if name == "values" => {
            let ids = fields.iter().filter_map(|field| field.at("id").as_str());
            let values: Object = ids
                .filter_map(|id| Some((id, values.get(id)?.clone())))
                .collect();
            (name, values.into())
        }
        value => (name, value),
    });
    shown.collect()
}

pub async fn read(call: Call, input: Value) -> Result<Value, Error> {
    let page = input.at("pageId").as_str().unwrap_or_default();
    limit(&call.services.page_lists.reads, READS, &call, page)?;
    let reason = "read a list through a page shared with this reader";
    let connected = connected(&call, &input, reason).await?;
    let cursor = input.at("cursor").as_str();
    let Connected {
        owner,
        collection,
        list,
        fields,
        can,
    } = connected;
    let (records, next) = shown_in_page(&owner, &collection, None, cursor).await?;
    let records = records.into_iter().map(|it| shown_record(it, &fields));
    let records: Vec<Object> = records.collect();
    let read: Object = [
        ("name", list.name.into()),
        ("records", records.into()),
        ("fields", fields.into()),
        ("nextCursor", next.into()),
        ("can", Value::from(can)),
    ]
    .into_iter()
    .collect();
    Ok(read.into())
}

fn written(record: Option<Object>) -> Value {
    let written: Object = [("record", record)].into_iter().collect();
    written.into()
}

/// The page can only offer the fields it shows, and records of a list it also shows.
fn check_values(values: &Object, fields: &[Value]) -> Result<(), ClientError> {
    for id in values.keys() {
        let field = fields
            .iter()
            .find(|field| field.at("id").as_str() == Some(id));
        let message = match field {
            None => format!("This page has no field \"{id}\""),
            Some(field)
                if field.at("type").as_str() == Some("relation")
                    && !field.at("source").is_truthy() =>
            {
                let name = field.at("name").as_str().unwrap_or_default();
                format!("\"{name}\" can't be changed here")
            }
            Some(_) => continue,
        };
        return Err(ClientError::new(Kind::BadRequest, message));
    }
    Ok(())
}

pub async fn write(call: Call, input: Value) -> Result<Value, Error> {
    let page = input.at("pageId").as_str().unwrap_or_default();
    limit(&call.services.page_lists.writes, WRITES, &call, page)?;
    let reason = "change a list through a page shared with this reader";
    let connected = connected(&call, &input, reason).await?;
    let change = input.at("change");
    let kind = change.at("kind").as_str().unwrap_or_default();
    // Undoing a delete is part of being able to delete.
    let needed = if kind == "restore" { "delete" } else { kind };
    if !connected.can.contains(&needed) {
        let message = "You can't make this change on this page";
        return Err(ClientError::new(Kind::Forbidden, message).into());
    }
    let Connected {
        owner,
        collection,
        fields,
        ..
    } = connected;
    let record = match change.at("recordId").as_str() {
        Some(record) => record.to_owned(),
        // A repeated request adds the record once.
        None => {
            let user = Value::from(call.actor.user_id.as_str());
            let named = [
                input.at("pageId"),
                input.at("sourceId"),
                &user,
                change.at("clientNonce"),
            ];
            digest(&json_text(&named)).chars().take(32).collect()
        }
    };
    let mut asked: Object = [("collectionId", collection.as_str())]
        .into_iter()
        .collect();
    match kind {
        "delete" | "restore" => {
            asked.insert("recordId", record.as_str());
            asked.insert("archived", kind == "delete");
            archive_in(&owner, &asked.into()).await?;
            if kind == "delete" {
                return Ok(written(None));
            }
        }
        _ => {
            let values = change.at("values");
            check_values(values.as_object().unwrap_or(&Object::new()), &fields)?;
            asked.insert("values", values.clone());
            if kind == "update" {
                asked.insert("recordId", record.as_str());
            }
            let author = Author {
                user_id: &call.actor.user_id,
                record: Some(&record),
            };
            match save_as(&owner, &author, &asked.into()).await {
                Err(Error::Database(error)) if kind == "create" && error.is_unique_violation() => {}
                saved => {
                    saved?;
                }
            }
        }
    }
    let (records, _) = shown_in_page(&owner, &collection, Some(&record), None).await?;
    let record = records.into_iter().next();
    Ok(written(record.map(|record| shown_record(record, &fields))))
}
