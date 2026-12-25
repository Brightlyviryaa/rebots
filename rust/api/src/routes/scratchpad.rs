//! The notes a bot keeps for later. Mirrors the scratchpad half of `apps/api/src/routes/memory.ts`
//! and `packages/adapters/src/tasks/scratchpad-tools.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::trim;
use rakazo_db::Row;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};

use super::{moment, ok, text};
use crate::bots;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "scratchpad/create" => create,
    "scratchpad/list" => list,
    "scratchpad/remove" => remove,
    "scratchpad/update" => update,
];

const ITEM: &str = r#""id", "botId", "title", "status", "notes", "createdAt", "updatedAt""#;

fn item(row: &Row) -> Result<Value, Error> {
    let status: &str = row.try_get(3)?;
    let status = Some(status).filter(|status| ["open", "parked", "done"].contains(status));
    let item: Object = [
        ("id", text(row, 0)?),
        ("botId", text(row, 1)?),
        ("title", text(row, 2)?),
        ("status", status.unwrap_or("open").into()),
        ("notes", text(row, 4)?),
        ("createdAt", moment(row, 5)?),
        ("updatedAt", moment(row, 6)?),
    ]
    .into_iter()
    .collect();
    Ok(item.into())
}

/// The bot's shared notes, or the member's own with a private bot.
async fn list(call: Call, input: Value) -> Result<Value, Error> {
    let bot = bots::get(&call, input.at("botId").as_str().unwrap_or_default()).await?;
    let member = bot.private.then_some(&call.actor.user_id);
    let status = input.at("status").as_str();
    let statuses = status.map_or(vec!["open", "parked"], |status| vec![status]);
    let statuses: Vec<String> = statuses.into_iter().map(str::to_owned).collect();
    let every = status.is_none() && input.at("includeDone").is_truthy();
    let sql = format!(
        r#"SELECT {ITEM} FROM "scratchpad_items" WHERE "spaceId" = $1 AND "botId" = $2
            AND "memberUserId" IS NOT DISTINCT FROM $3 AND ($4 OR "status" = ANY($5))
        ORDER BY "updatedAt" DESC, "createdAt" DESC"#
    );
    let params: [&dyn Param; 5] = [&call.actor.space_id, &bot.id, &member, &every, &statuses];
    let rows = call.db.rows(&sql, &params).await?;
    let items = rows.iter().map(item).collect::<Result<Vec<_>, _>>()?;
    Ok(items.into())
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let before = bots::get(&call, input.at("botId").as_str().unwrap_or_default()).await?;
    let drafted = input.at("conversationMode").as_str();
    let drafted = drafted.map_or(before.private, |mode| mode == "private");
    let tx = call.db.begin(Options::default()).await?;
    let bot = bots::Control::locked(&tx, &call.actor, &before.id).await?;
    if drafted != bot.private {
        return Err(bots::chat_moved());
    }
    let sql = format!(
        r#"INSERT INTO "scratchpad_items"
            ("id", "spaceId", "botId", "userId", "memberUserId", "title", "status", "notes", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9) RETURNING {ITEM}"#
    );
    let params: [&dyn Param; 9] = [
        &row_id::create()?,
        space,
        &before.id,
        user,
        &bot.private.then_some(user),
        &Name(trim(input.at("title").as_str().unwrap_or_default())),
        &input.at("status").as_str(),
        &trim(input.at("notes").as_str().unwrap_or_default()),
        &Timestamp::now(),
    ];
    let row = tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
    tx.commit().await?;
    item(&row)
}

/// A note the member may change, with its status. Shared notes are changed only by those who may
/// change the bot.
async fn editable(tx: &Transaction, call: &Call, id: &str) -> Result<String, Error> {
    let sql = r#"SELECT "botId", "memberUserId" IS NULL, "status" FROM "scratchpad_items"
        WHERE "id" = $1 AND "spaceId" = $2 AND ("memberUserId" IS NULL OR "memberUserId" = $3)"#;
    let params: [&dyn Param; 3] = [&id, &call.actor.space_id, &call.actor.user_id];
    let row = tx.first(sql, &params).await?.ok_or(Error::Missing)?;
    if row.try_get(1)? {
        bots::changeable(tx, &call.actor, row.try_get(0)?).await?;
    }
    Ok(row.try_get(2)?)
}

async fn update(call: Call, input: Value) -> Result<Value, Error> {
    let id = input.at("itemId").as_str().unwrap_or_default();
    let tx = call.db.begin(Options::default()).await?;
    let before = editable(&tx, &call, id).await?;
    let title = input.at("title").as_str().map(trim).map(Name);
    let notes = input.at("notes").as_str().map(trim);
    let status = input.at("status").as_str().filter(|next| *next != before);
    let now = Timestamp::now();
    let done = (status == Some("done")).then_some(now);
    let row = if title.is_none() && notes.is_none() && status.is_none() {
        let sql = format!(r#"SELECT {ITEM} FROM "scratchpad_items" WHERE "id" = $1"#);
        tx.first(&sql, &[&id]).await?
    } else {
        let sql = format!(
            r#"UPDATE "scratchpad_items" SET "title" = COALESCE($2, "title"), "notes" = COALESCE($3, "notes"),
                "status" = COALESCE($4, "status"), "updatedAt" = $5,
                "userCompletedAt" = CASE WHEN $4::text IS NULL THEN "userCompletedAt" ELSE $6 END
            WHERE "id" = $1 RETURNING {ITEM}"#
        );
        let params: [&dyn Param; 6] = [&id, &title, &notes, &status, &now, &done];
        tx.first(&sql, &params).await?
    };
    tx.commit().await?;
    item(&row.ok_or(Error::Missing)?)
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    let id = input.at("itemId").as_str().unwrap_or_default();
    let tx = call.db.begin(Options::default()).await?;
    editable(&tx, &call, id).await?;
    let sql = r#"DELETE FROM "scratchpad_items" WHERE "id" = $1"#;
    tx.execute(sql, &[&id]).await?;
    tx.commit().await?;
    Ok(ok())
}
