//! The sections a Space's chats are filed in. Mirrors the sections of
//! `packages/db/src/bots/bot-repository.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::Row;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};

use super::{given, moment, text};
use crate::bots;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::spaces::{is_owner, lock_for_content};

pub const PROCEDURES: [(&str, Handler); 4] = procedures![
    "botSections/create" => create,
    "botSections/list" => list,
    "botSections/remove" => remove,
    "botSections/update" => update,
];

const SECTION: &str = r#""id", "name", "position", "createdAt", "updatedAt""#;

pub fn section(row: &Row) -> Result<Value, Error> {
    let section = [
        ("id", text(row, 0)?),
        ("name", text(row, 1)?),
        ("position", row.try_get::<_, i32>(2)?.into()),
        ("createdAt", moment(row, 3)?),
        ("updatedAt", moment(row, 4)?),
    ];
    Ok(section.into_iter().collect::<Object>().into())
}

fn name_taken() -> Error {
    ClientError::new(Kind::Conflict, "Section name already used").into()
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    let sql = format!(
        r#"SELECT {SECTION} FROM "bot_sections" WHERE "spaceId" = $1 ORDER BY "position", "createdAt""#
    );
    let rows = call.db.rows(&sql, &[&call.actor.space_id]).await?;
    let sections = rows.iter().map(section).collect::<Result<_, _>>()?;
    Ok(Value::Array(sections))
}

/// A chat to file in the section, which the member may change.
async fn chat<'a>(
    call: &Call,
    tx: &Transaction,
    input: &'a Value,
) -> Result<Option<(&'static str, &'a str)>, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let named = |name: &str| input.at(name).as_str().filter(|id| !id.is_empty());
    if let Some(bot) = named("botId") {
        let owner = is_owner(tx, space, user).await?;
        let visible = bots::visible("bot", "$3");
        let sql = format!(
            r#"SELECT 1 FROM "bots" AS bot WHERE bot."id" = $1 AND bot."spaceId" = $2
                AND bot."archivedAt" IS NULL AND ($4 OR {visible})"#
        );
        let params: [&dyn Param; 4] = [&bot, space, user, &owner];
        tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
        bots::assert_changeable(tx, &call.actor, bot).await?;
        return Ok(Some(("bots", bot)));
    }
    let Some(group) = named("groupId") else {
        return Ok(None);
    };
    let sql = r#"SELECT 1 FROM "chat_groups" WHERE "id" = $1 AND "spaceId" = $2 AND "archivedAt" IS NULL"#;
    tx.first(sql, &[&group, space])
        .await?
        .ok_or(Error::Missing)?;
    Ok(Some(("chat_groups", group)))
}

/// Makes a section, or files a chat in the one that has the name already.
async fn create(call: Call, input: Value) -> Result<Value, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let name = given(&input, "name");
    let tx = call.db.begin(Options::default()).await?;
    let chat = chat(&call, &tx, &input).await?;
    lock_for_content(&tx, &call.actor).await?;
    let sql = format!(
        r#"SELECT {SECTION} FROM "bot_sections" WHERE "spaceId" = $1 AND "name" = $2
            ORDER BY "position", "createdAt" LIMIT 1"#
    );
    let found = match tx.first(&sql, &[space, &name]).await? {
        Some(_) if chat.is_none() => return Err(name_taken()),
        Some(row) => row,
        None => {
            let sql = format!(
                r#"INSERT INTO "bot_sections" ("id", "spaceId", "userId", "name", "position", "createdAt", "updatedAt")
                SELECT $1, $2, $3, $4, coalesce(max("position"), -1) + 1, $5, $5
                    FROM "bot_sections" WHERE "spaceId" = $2
                RETURNING {SECTION}"#
            );
            let now = Timestamp::now();
            let params: [&dyn Param; 5] = [&row_id::create()?, space, user, &Name(name), &now];
            tx.first(&sql, &params).await?.ok_or(Error::Missing)?
        }
    };
    let made = section(&found)?;
    if let Some((table, id)) = chat {
        let sql =
            format!(r#"UPDATE "{table}" SET "sectionId" = $2, "updatedAt" = $3 WHERE "id" = $1"#);
        tx.execute(&sql, &[&id, &given(&made, "id"), &Timestamp::now()])
            .await?;
    }
    tx.commit().await?;
    Ok(made)
}

async fn update(call: Call, input: Value) -> Result<Value, Error> {
    let space = &call.actor.space_id;
    let (id, name) = (given(&input, "sectionId"), given(&input, "name"));
    let tx = call.db.begin(Options::default()).await?;
    let sql = format!(r#"SELECT {SECTION} FROM "bot_sections" WHERE "id" = $1 AND "spaceId" = $2"#);
    let row = tx.first(&sql, &[&id, space]).await?.ok_or(Error::Missing)?;
    if row.try_get::<_, &str>(1)? == name {
        return section(&row);
    }
    // One change at a time, so two members cannot both end up with one name.
    lock_for_content(&tx, &call.actor).await?;
    let sql = r#"SELECT 1 FROM "bot_sections" WHERE "spaceId" = $1 AND "name" = $2 AND "id" <> $3 LIMIT 1"#;
    if tx.first(sql, &[space, &name, &id]).await?.is_some() {
        return Err(name_taken());
    }
    let sql = format!(
        r#"UPDATE "bot_sections" SET "name" = $2, "updatedAt" = $3 WHERE "id" = $1 RETURNING {SECTION}"#
    );
    let row = tx
        .first(&sql, &[&id, &Name(name), &Timestamp::now()])
        .await?;
    let changed = section(&row.ok_or(Error::Missing)?)?;
    tx.commit().await?;
    Ok(changed)
}

/// Takes the section away. Its chats stay, in no section.
async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "sectionId");
    let tx = call.db.begin(Options::default()).await?;
    // Chats cannot be filed in it meanwhile.
    let sql = r#"SELECT 1 FROM "bot_sections" WHERE "id" = $1 AND "spaceId" = $2 FOR UPDATE"#;
    tx.first(sql, &[&id, &call.actor.space_id])
        .await?
        .ok_or(Error::Missing)?;
    let mut released = [("releasedBots", "bots"), ("releasedGroups", "chat_groups")]
        .map(|(name, table)| (name, table, Value::Null));
    for (_, table, count) in &mut released {
        let sql = format!(r#"SELECT count(*)::int FROM "{table}" WHERE "sectionId" = $1"#);
        let row = tx.first(&sql, &[&id]).await?.ok_or(Error::Missing)?;
        *count = row.try_get::<_, i32>(0)?.into();
    }
    let sql = r#"DELETE FROM "bot_sections" WHERE "id" = $1"#;
    tx.execute(sql, &[&id]).await?;
    tx.commit().await?;
    let released = released.map(|(name, _, count)| (name, count));
    let removed = [("id", Value::from(id))].into_iter().chain(released);
    Ok(removed.collect::<Object>().into())
}
