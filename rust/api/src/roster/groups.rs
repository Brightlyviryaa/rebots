//! A Space's group chats as one member sees them.

use std::collections::HashMap;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::trim;
use rakazo_core::names::is_readable;
use rakazo_db::query::{Options, Queries, Scoped, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};

use super::{Run, STATE, State, active_runs, avatar_set, busy, previews};
use crate::auth::session::Actor;
use crate::bots;
use crate::inbox::GROUP_MIN;
use crate::routes::{moment, space_owner, text};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::lock_for_content;

const GROUP_MAX: usize = 10;

pub enum Which<'a> {
    Active,
    /// Archived ones, and those left with too few bots to open. No other list shows them, so this
    /// is where they are restored.
    Closed,
    One(&'a str),
}

/// A bot of a group.
pub struct Member {
    pub bot: String,
    pub name: String,
    pub color: String,
    pub avatar_set: &'static str,
    pub archived: bool,
}

/// Each group's bots in the order they were given.
async fn members(db: &Scoped, groups: &[String]) -> Result<HashMap<String, Vec<Member>>, Error> {
    let sql = r#"SELECT member."groupId", bot."id", bot."name", bot."color", bot."avatarSet", bot."archivedAt" IS NOT NULL
        FROM "chat_group_members" AS member JOIN "bots" AS bot ON bot."id" = member."botId"
        WHERE member."groupId" = ANY($1) ORDER BY member."createdAt", member."botId""#;
    let mut members: HashMap<String, Vec<Member>> = HashMap::new();
    for row in db.rows(sql, &[&groups]).await? {
        let member = Member {
            bot: row.try_get(1)?,
            name: row.try_get(2)?,
            color: row.try_get(3)?,
            avatar_set: avatar_set(row.try_get(4)?),
            archived: row.try_get(5)?,
        };
        members.entry(row.try_get(0)?).or_default().push(member);
    }
    Ok(members)
}

/// The bots of a group, with what each is doing.
pub fn shown_members(members: &[Member], runs: &HashMap<String, Vec<Run>>) -> Value {
    let shown = members.iter().map(|member| {
        let status = runs.get(&member.bot).and_then(busy).unwrap_or("idle");
        let shown = [
            ("botId", Value::from(member.bot.as_str())),
            ("name", member.name.as_str().into()),
            ("color", member.color.as_str().into()),
            ("avatarSet", member.avatar_set.into()),
            ("status", status.into()),
        ];
        shown.into_iter().collect::<Object>().into()
    });
    Value::Array(shown.collect())
}

/// Whether enough of the bots are there to talk in a group.
fn opens(members: &[Member]) -> bool {
    let active = members.iter().filter(|member| !member.archived).count();
    i64::try_from(active).is_ok_and(|active| active >= GROUP_MIN)
}

pub async fn list(call: &Call, which: Which<'_>) -> Result<Vec<Value>, Error> {
    let space = std::slice::from_ref(&call.actor.space_id);
    read(call, &call.db, space, which).await
}

/// The groups of these Spaces, pinned first, then those that changed last.
pub async fn read(
    call: &Call,
    db: &Scoped,
    spaces: &[String],
    which: Which<'_>,
) -> Result<Vec<Value>, Error> {
    let user = &call.actor.user_id;
    let (closed, one) = match which {
        Which::Active => (false, None),
        Which::Closed => (true, None),
        Which::One(id) => (false, Some(id)),
    };
    // A chat list passes over the empty message that ends a call.
    let sql = format!(
        r#"SELECT chat."id", chat."name", chat."pinned", chat."sectionId", chat."archivedAt", chat."createdAt",
            chat."updatedAt", thread."id", newest."id", newest."blocks", {STATE}, chat."spaceId"
        FROM "chat_groups" AS chat
        LEFT JOIN "threads" AS thread ON thread."groupId" = chat."id"
        LEFT JOIN "thread_reads" AS state ON state."threadId" = thread."id" AND state."userId" = $2
        LEFT JOIN LATERAL (
            SELECT "id", "blocks" FROM "messages" WHERE "threadId" = thread."id"
                AND ($3::text IS NOT NULL OR NOT "blocks" @> '[{{"kind":"voice_call"}}]')
            ORDER BY "seq" DESC LIMIT 1
        ) AS newest ON true
        WHERE chat."spaceId" = ANY($1) AND ($3::text IS NULL OR chat."id" = $3)
            AND CASE WHEN $4 THEN chat."archivedAt" IS NOT NULL OR EXISTS (
                SELECT 1 FROM "chat_group_members" AS member JOIN "bots" AS bot ON bot."id" = member."botId"
                WHERE member."groupId" = chat."id" AND bot."archivedAt" IS NOT NULL
            ) ELSE chat."archivedAt" IS NULL END
        ORDER BY chat."pinned" DESC, chat."updatedAt" DESC"#
    );
    let params: [&dyn Param; 4] = [&spaces, user, &one, &closed];
    let rows = db.rows(&sql, &params).await?;
    let ids = rows.iter().map(|row| Ok(row.try_get(0)?));
    let ids = ids.collect::<Result<Vec<String>, Error>>()?;
    let mut members = members(db, &ids).await?;
    let bots = members.values().flatten().map(|member| member.bot.clone());
    let mut bots: Vec<_> = bots.collect();
    bots.sort_unstable();
    bots.dedup();
    let runs = active_runs(db, &bots, None).await?;
    let mut groups = Vec::with_capacity(rows.len());
    for (row, id) in rows.iter().zip(ids) {
        let mut members = members.remove(&id).unwrap_or_default();
        let archived: Option<Timestamp> = row.try_get(4)?;
        // One that closed still names its archived bots.
        let open = opens(&members);
        if open == closed && archived.is_none() {
            continue;
        }
        if !closed {
            members.retain(|member| !member.archived);
        }
        let space: &str = row.try_get(13)?;
        let thread: Option<String> = row.try_get(7)?;
        let thread = thread.ok_or(Error::NotFound("Group is missing its thread"))?;
        let preview = previews::of_row(&call.services, row, 8, &thread, space).await?;
        let state = State::read(row, 10)?;
        let group = [
            ("id", Value::from(id)),
            ("spaceId", space.into()),
            ("name", text(row, 1)?),
            ("pinned", row.try_get::<_, bool>(2)?.into()),
            ("sectionId", text(row, 3)?),
            ("archivedAt", archived.map(Timestamp::iso).into()),
            ("members", shown_members(&members, &runs)),
            ("threadId", thread.into()),
            ("preview", preview.into()),
            ("unread", state.unread.into()),
            ("snoozedUntil", state.snoozed_until),
            ("muted", state.muted.unwrap_or_default().into()),
            ("createdAt", moment(row, 5)?),
            ("updatedAt", moment(row, 6)?),
        ];
        groups.push(group.into_iter().collect::<Object>().into());
    }
    Ok(groups)
}

/// A group that can be opened.
pub async fn get(call: &Call, id: &str) -> Result<Value, Error> {
    let groups = list(call, Which::One(id)).await?;
    groups.into_iter().next().ok_or(Error::Missing)
}

fn restricted() -> Error {
    let message = "Bots with restricted access cannot be added to group chats.";
    ClientError::new(Kind::Conflict, message).into()
}

/// Refuses bots the member cannot see, archived ones, and ones only chosen people reach.
pub async fn assert_open(call: &Call, bots: &[String]) -> Result<(), Error> {
    let owner = space_owner(call).await?;
    let sql = format!(
        r#"SELECT bot."access" = 'selected' FROM "bots" AS bot
        WHERE bot."id" = ANY($1) AND bot."spaceId" = $2 AND bot."archivedAt" IS NULL AND ($4 OR {})"#,
        bots::visible("bot", "$3")
    );
    let params: [&dyn Param; 4] = [&bots, &call.actor.space_id, &call.actor.user_id, &owner];
    let rows = call.db.rows(&sql, &params).await?;
    assert_each_open(&rows, bots)
}

fn assert_each_open(rows: &[rakazo_db::Row], bots: &[String]) -> Result<(), Error> {
    if rows.len() != bots.len() {
        return Err(Error::Missing);
    }
    for row in rows {
        if row.try_get(0)? {
            return Err(restricted());
        }
    }
    Ok(())
}

/// Holds the bots, always in the same order, so none is archived or restricted meanwhile.
pub async fn lock_bots(tx: &Transaction, actor: &Actor, bots: &[String]) -> Result<(), Error> {
    let sql = r#"SELECT "access" = 'selected' FROM "bots"
        WHERE "id" = ANY($1) AND "spaceId" = $2 AND "archivedAt" IS NULL ORDER BY "id" FOR UPDATE"#;
    let rows = tx.rows(sql, &[&bots, &actor.space_id]).await?;
    assert_each_open(&rows, bots)
}

/// Puts the bots into the group in the order they are given.
pub async fn add_members(tx: &Transaction, group: &str, bots: &[String]) -> Result<(), Error> {
    let ids = bots.iter().map(|_| row_id::create());
    let ids = ids.collect::<Result<Vec<_>, _>>()?;
    // A millisecond apart, which keeps their order.
    let sql = r#"INSERT INTO "chat_group_members" ("id", "groupId", "botId", "createdAt")
        SELECT member."id", $2, member."bot", $4::timestamp + (member."at" - 1) * interval '1 millisecond'
        FROM unnest($1::text[], $3::text[]) WITH ORDINALITY AS member("id", "bot", "at")"#;
    let params: [&dyn Param; 4] = [&ids, &group, &bots, &Timestamp::now()];
    tx.execute(sql, &params).await?;
    Ok(())
}

/// Makes a group of the bots, in the order they are given: the first answers a message that names
/// none of them.
pub async fn create(call: &Call, name: &str, bots: &[String]) -> Result<Value, Error> {
    let known = i64::try_from(bots.len()).is_ok_and(|count| count >= GROUP_MIN);
    if !known || bots.len() > GROUP_MAX {
        return Err(Error::Missing);
    }
    assert_open(call, bots).await?;
    let name = trim(name);
    let name = if is_readable(name)? { name } else { "" };
    let Actor { user_id, space_id } = &call.actor;
    let id = row_id::create()?;
    let now = Timestamp::now();
    let tx = call.db.begin(Options::default()).await?;
    lock_for_content(&tx, &call.actor).await?;
    lock_bots(&tx, &call.actor, bots).await?;
    let sql = r#"INSERT INTO "chat_groups" ("id", "spaceId", "userId", "name", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $5)"#;
    let params: [&dyn Param; 5] = [&id, space_id, user_id, &Name(name), &now];
    tx.execute(sql, &params).await?;
    add_members(&tx, &id, bots).await?;
    let sql =
        r#"INSERT INTO "threads" ("id", "spaceId", "groupId", "userId") VALUES ($1, $2, $3, $4)"#;
    let params: [&dyn Param; 4] = [&row_id::create()?, space_id, &id, user_id];
    tx.execute(sql, &params).await?;
    tx.commit().await?;
    get(call, &id).await
}
