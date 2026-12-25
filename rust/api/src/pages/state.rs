//! What a page keeps for each of its readers, encrypted where it is stored. Mirrors
//! `packages/db/src/pages/page-reader-state.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::json_text;
use rakazo_db::content::models::PAGE_READER_STATE;
use rakazo_db::content::{Content, RowRef, Write};
use rakazo_db::query::Queries;
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use crate::rpc::Services;
use crate::rpc::error::Error;
use crate::stored::StoredShape;

const KEYS_MAX: usize = 100;
const BYTES_MAX: usize = 64 * 1024;

const VALUES: StoredShape<'static> = StoredShape {
    table: "page_reader_states",
    name: "values",
    shape: "page/state",
};

/// Names and values in the order they were last saved, oldest first.
type Entries = Vec<(String, Value)>;

struct Saved {
    id: String,
    /// Nothing when what is stored is no such list.
    entries: Option<Entries>,
}

fn entries(services: &Services, stored: &Value) -> Option<Entries> {
    let pairs = stored.as_array()?.iter().map(|pair| match pair {
        Value::Array(pair) => match pair.as_slice() {
            [Value::String(name), value] => Some((name.clone(), value.clone())),
            _ => None,
        },
        _ => None,
    });
    let entries: Entries = pairs.collect::<Option<_>>()?;
    VALUES.read(services, &as_object(&entries).into())?;
    Some(entries)
}

fn as_object(entries: &Entries) -> Object {
    entries.iter().cloned().collect()
}

async fn saved(
    services: &Services,
    db: &impl Queries,
    page: &str,
    reader: &str,
) -> Result<Option<Saved>, Error> {
    let sql = r#"SELECT "id", "spaceId", "values" FROM "page_reader_states"
        WHERE "pageId" = $1 AND "userId" = $2"#;
    let Some(row) = db.first(sql, &[&page, &reader]).await? else {
        return Ok(None);
    };
    let (id, space): (String, String) = (row.try_get(0)?, row.try_get(1)?);
    let at = RowRef {
        id: &id,
        owner: reader,
        space_id: Some(&space),
    };
    let vault = services.db.vault();
    let values = vault.open_json(&PAGE_READER_STATE, &at, "values", row.try_get(2)?);
    let entries = entries(services, &values.await?.into());
    Ok(Some(Saved { id, entries }))
}

pub async fn read(
    services: &Services,
    db: &impl Queries,
    page: &str,
    reader: &str,
) -> Result<Value, Error> {
    let Some(saved) = saved(services, db, page, reader).await? else {
        return Ok(Object::new().into());
    };
    if saved.entries.is_none() {
        VALUES.warn(services, &saved.id, crate::stored::MISMATCH, None);
    }
    Ok(as_object(&saved.entries.unwrap_or_default()).into())
}

/// Adds the given values, which fit by themselves, in place of the oldest ones that then do not.
fn fit(saved: Entries, values: &Object) -> Entries {
    let kept = saved.into_iter().filter(|(name, _)| !values.contains(name));
    let kept: Entries = kept.collect();
    let given = values
        .iter()
        .map(|(name, value)| (name.into(), value.clone()));
    let mut all: Entries = kept;
    let old = all.len();
    all.extend(given);
    // Each entry is its name, a colon, its value and a comma; the braces make up for one comma.
    let sizes = all
        .iter()
        .map(|(name, value)| json_text(name).len() + json_text(value).len() + 2);
    let sizes: Vec<usize> = sizes.collect();
    let mut bytes = sizes.iter().sum::<usize>() + 1;
    let mut dropped = 0;
    for size in sizes.into_iter().take(old) {
        if all.len() - dropped <= KEYS_MAX && bytes <= BYTES_MAX {
            break;
        }
        bytes -= size;
        dropped += 1;
    }
    all.split_off(dropped)
}

/// Saves a reader's values over the ones already there. The caller holds the page's lock.
pub async fn save(
    services: &Services,
    db: &impl Queries,
    page: &str,
    space: &str,
    reader: &str,
    values: &Object,
) -> Result<(), Error> {
    let row = saved(services, db, page, reader).await?;
    if let Some(Saved { id, entries: None }) = &row {
        VALUES.report(services, id, "Replacing unreadable page reader state");
    }
    let (id, entries) = match row {
        Some(saved) => (Some(saved.id), saved.entries.unwrap_or_default()),
        None => (None, Entries::new()),
    };
    let before = as_object(&entries);
    let merged = fit(entries, values);
    if id.is_some() && as_object(&merged) == before {
        return Ok(());
    }
    let pairs = merged
        .into_iter()
        .map(|(name, value)| Value::Array(vec![name.into(), value]));
    let pairs = Value::Array(pairs.collect());
    let (write, record) = match &id {
        Some(id) => (Write::Update, id.clone()),
        None => (Write::Create, row_id::create()?),
    };
    let at = RowRef {
        id: &record,
        owner: reader,
        space_id: Some(space),
    };
    let given = [("values", Content::Json(pairs.into()))];
    let vault = services.db.vault();
    let stored = vault.seal(&PAGE_READER_STATE, &at, write, &given).await?;
    let [(_, plain)] = given;
    let sealed = stored.values.into_iter().next().unwrap_or(plain);
    let now = Timestamp::now();
    if id.is_some() {
        let sql =
            r#"UPDATE "page_reader_states" SET "values" = $2, "updatedAt" = $3 WHERE "id" = $1"#;
        db.execute(sql, &[&record, &sealed, &now]).await?;
    } else {
        let sql = r#"INSERT INTO "page_reader_states" ("id", "pageId", "userId", "spaceId", "values", "updatedAt")
            VALUES ($1, $2, $3, $4, $5, $6)"#;
        let params: [&dyn Param; 6] = [&record, &page, &reader, &space, &sealed, &now];
        db.execute(sql, &params).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_oldest_values_make_room() {
        let saved: Entries = (0..KEYS_MAX)
            .map(|index| (format!("k{index}"), Value::from("v".repeat(650))))
            .collect();
        let values: Object = [("k5", "x".repeat(3_000)), ("new", "y".into())]
            .into_iter()
            .collect();
        let kept = fit(saved, &values);
        let bytes = json_text(&Value::from(as_object(&kept))).len();
        assert!(bytes <= BYTES_MAX && bytes + 660 > BYTES_MAX, "{bytes}");
        assert_eq!(kept.last().map(|(name, _)| name.as_str()), Some("new"));
        assert_ne!(kept.first().map(|(name, _)| name.as_str()), Some("k0"));
    }
}
