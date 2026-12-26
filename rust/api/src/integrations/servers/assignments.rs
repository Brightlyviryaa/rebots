//! Which of a member's bots use which tool servers. Mirrors `mcp.assignments` and
//! `mcp.servers.agents` in `apps/api/src/routes/mcp.ts`, and `assignMcpServer` in
//! `apps/api/src/integrations/assign-mcp-server.ts`.

use std::collections::HashSet;

use rakazo_contract::value::{Object, Value};
use rakazo_db::Row;
use rakazo_db::query::{Queries, Transaction, retry_conflicts};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use super::cards::{Answer, Lost, lock_assignments, lock_servers, reopen, tell};
use super::sign_in::SignIn;
use super::{Server, own_server, server_in};
use crate::auth::session::Actor;
use crate::bots::{Control, assert_can_change, can_view};
use crate::integrations::{connected_prompt, permits};
use crate::organizations::managed;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::{self, HOLDING, HOLDS_CHAT, Queued};
use crate::threads::{assert_visible, locking};

/// What `shown` reads, of assignments named `own`.
const COLUMNS: &str = r#"own."id", own."botId", own."serverId", own."allowAllTools", own."allowedTools", own."createdAt", own."updatedAt""#;

fn shown(row: &Row) -> Result<Value, Error> {
    let text = |index| Ok::<_, Error>(Value::from(row.try_get::<_, &str>(index)?));
    let time = |index| Ok::<_, Error>(Value::from(row.try_get::<_, Timestamp>(index)?.iso()));
    let tools = Value::from(row.try_get::<_, serde_json::Value>(4)?);
    let tools = tools.as_array().unwrap_or_default().iter();
    let tools: Vec<Value> = tools
        .filter(|tool| tool.as_str().is_some())
        .cloned()
        .collect();
    let shown = [
        ("id", text(0)?),
        ("botId", text(1)?),
        ("serverId", text(2)?),
        ("allowAllTools", row.try_get::<_, bool>(3)?.into()),
        ("allowedTools", tools.into()),
        ("createdAt", time(5)?),
        ("updatedAt", time(6)?),
    ];
    Ok(shown.into_iter().collect::<Object>().into())
}

/// The member's assignments that a condition over `$3` on leaves, oldest first.
async fn rows(
    db: &impl Queries,
    actor: &Actor,
    condition: &str,
    further: &[&dyn Param],
) -> Result<Vec<Value>, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "bot_mcp_servers" AS own
        WHERE own."spaceId" = $1 AND own."userId" = $2 AND {condition} ORDER BY own."createdAt""#
    );
    let mut params: Vec<&dyn Param> = vec![&actor.space_id, &actor.user_id];
    params.extend(further);
    let rows = db.rows(&sql, &params).await?;
    rows.iter().map(shown).collect()
}

/// Holds while the member can use the server here.
fn usable() -> String {
    let here = server_in("item");
    format!(
        r#"EXISTS (SELECT 1 FROM "mcp_servers" AS item WHERE item."id" = own."serverId" AND {here})"#
    )
}

const ACTIVE_BOT: &str =
    r#"EXISTS (SELECT 1 FROM "bots" WHERE "id" = own."botId" AND "archivedAt" IS NULL)"#;

pub async fn all(call: &Call) -> Result<Value, Error> {
    let condition = format!("{ACTIVE_BOT} AND {}", usable());
    Ok(rows(&call.db, &call.actor, &condition, &[]).await?.into())
}

pub async fn list(call: &Call, bot: &str) -> Result<Value, Error> {
    if !can_view(call, bot).await? {
        return Err(Error::Missing);
    }
    let condition = format!(r#"own."botId" = $3 AND {}"#, usable());
    Ok(rows(&call.db, &call.actor, &condition, &[&bot])
        .await?
        .into())
}

/// Refuses a member who may not edit the bot. The servers a bot uses are the member's own, so that
/// its chats are private limits nobody.
async fn assert_editable(tx: &Transaction, actor: &Actor, bot: &str) -> Result<(), Error> {
    let control = Control::read(tx, actor, bot).await?.shared();
    assert_can_change(tx, actor, bot, &control).await
}

pub async fn assign(
    call: &Call,
    tx: &Transaction,
    bot: &str,
    server: &str,
) -> Result<Value, Error> {
    let Actor { user_id, space_id } = &call.actor;
    assert_editable(tx, &call.actor, bot).await?;
    let sql = format!(
        r#"SELECT item."installId", item."organizationId" IS NOT NULL FROM "mcp_servers" AS item
        WHERE item."id" = $3 AND item."enabled" AND {}"#,
        server_in("item")
    );
    let row = tx.first(&sql, &[space_id, user_id, &server]).await?;
    let row = row.ok_or(Error::Missing)?;
    let asked = permits::Server {
        id: server.to_owned(),
        install: row.try_get(0)?,
        is_shared: row.try_get(1)?,
    };
    permits::assert_server(tx, &call.actor, &asked).await?;
    let sql = r#"INSERT INTO "bot_mcp_servers" ("id", "spaceId", "userId", "botId", "serverId", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $6, $6) ON CONFLICT ("botId", "serverId", "userId") DO NOTHING"#;
    let (id, now) = (row_id::create()?, Timestamp::now());
    let params: [&dyn Param; 6] = [&id, space_id, user_id, &bot, &server, &now];
    tx.execute(sql, &params).await?;
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "bot_mcp_servers" AS own
        WHERE own."botId" = $1 AND own."serverId" = $2 AND own."userId" = $3"#
    );
    let row = tx.first(&sql, &[&bot, &server, user_id]).await?;
    shown(&row.ok_or(Error::Missing)?)
}

/// Has the bot carry on in the chat where the server was approved, unless it is at work there or
/// no longer in it.
async fn carry_on(
    call: &Call,
    tx: &Transaction,
    answer: &Answer<'_>,
    thread: &str,
) -> Result<Option<String>, Error> {
    let Actor { user_id, space_id } = &call.actor;
    let sql = format!(
        r#"SELECT item."name" FROM "mcp_servers" AS item WHERE item."id" = $3 AND {}
            AND EXISTS (SELECT 1 FROM "threads" AS thread WHERE thread."id" = $5 AND thread."spaceId" = $1
                AND (thread."botId" = $4 OR (thread."memberBotId" = $4 AND thread."memberUserId" = $2)
                    OR EXISTS (SELECT 1 FROM "chat_groups" AS chat
                        JOIN "chat_group_members" AS member ON member."groupId" = chat."id" AND member."botId" = $4
                        WHERE chat."id" = thread."groupId" AND chat."archivedAt" IS NULL)))
            AND EXISTS (SELECT 1 FROM "bots" WHERE "id" = $4 AND "spaceId" = $1 AND "archivedAt" IS NULL)
            AND NOT EXISTS (SELECT 1 FROM "runs" AS run WHERE run."threadId" = $5 AND run."botId" = $4
                AND run."status" IN {HOLDING} AND {HOLDS_CHAT})"#,
        server_in("item")
    );
    let params: [&dyn Param; 5] = [space_id, user_id, &answer.server, &answer.bot, &thread];
    let Some(row) = tx.first(&sql, &params).await? else {
        return Ok(None);
    };
    let work = Queued {
        bot: answer.bot,
        thread,
        user: user_id,
        trigger: "user",
    };
    let prompt = connected_prompt::server(row.try_get(0)?);
    work.record(call, tx, prompt).await.map(Some)
}

fn answer(input: &Value, connects: bool) -> Answer<'_> {
    Answer {
        bot: given(input, "botId"),
        server: given(input, "serverId"),
        thread: input.at("threadId").as_str(),
        message: input.at("messageId").as_str(),
        connects,
    }
}

/// Lets the bot use the server, and answers the cards on which it asked for that.
pub async fn approve(call: &Call, input: &Value) -> Result<Value, Error> {
    let answer = answer(input, true);
    if let Some(thread) = answer.thread {
        assert_visible(call, thread).await?;
    }
    let threads = answer.threads(call).await?;
    let approved = retry_conflicts(async || {
        let tx = call.db.begin(locking()).await?;
        let decided = answer.decide(call, &tx, &threads).await?;
        if !decided.assigns {
            return Err(Error::Missing);
        }
        let assigned = assign(call, &tx, answer.bot, answer.server).await?;
        let run = match answer.thread {
            Some(thread) if decided.resolved => carry_on(call, &tx, &answer, thread).await?,
            _ => None,
        };
        tx.commit().await?;
        Ok((decided.events, assigned, run))
    });
    let (events, assigned, run) = approved.await?;
    tell(call, &events);
    if let Some(run) = run {
        runs::wake(call, &run).await;
    }
    Ok(assigned)
}

/// Answers the cards only. A card that is out of date takes no server away from a bot.
pub async fn dismiss(call: &Call, input: &Value) -> Result<(), Error> {
    let answer = answer(input, false);
    let threads = answer.threads(call).await?;
    let events = retry_conflicts(async || {
        let tx = call.db.begin(locking()).await?;
        let decided = answer.decide(call, &tx, &threads).await?;
        tx.commit().await?;
        Ok::<_, Error>(decided.events)
    });
    tell(call, &events.await?);
    Ok(())
}

/// Gives the bot exactly these of the member's servers.
pub async fn replace(call: &Call, input: &Value) -> Result<Value, Error> {
    let actor = &call.actor;
    let Actor { user_id, space_id } = actor;
    let bot = given(input, "botId");
    let asked = input.at("assignments").as_array().unwrap_or_default();
    let servers: Vec<String> = asked
        .iter()
        .map(|one| given(one, "serverId").to_owned())
        .collect();
    let tools: serde_json::Value = asked
        .iter()
        .map(|one| serde_json::Value::from(one.clone()))
        .collect();
    let replaced = retry_conflicts(async || {
        let tx = call.db.begin(locking()).await?;
        assert_editable(&tx, actor, bot).await?;
        lock_assignments(&tx, actor).await?;
        lock_servers(&tx, actor, &servers).await?;
        let sql = format!(
            r#"SELECT count(*) FROM "mcp_servers" AS item WHERE item."id" = ANY($3) AND {}"#,
            server_in("item")
        );
        let known = tx.first(&sql, &[space_id, user_id, &servers]).await?;
        let known: i64 = known.ok_or(Error::Missing)?.try_get(0)?;
        if usize::try_from(known).ok() != Some(servers.len()) {
            return Err(Error::Missing);
        }
        let sql = r#"SELECT "serverId" FROM "bot_mcp_servers"
            WHERE "spaceId" = $1 AND "userId" = $2 AND "botId" = $3 AND "serverId" <> ALL($4)"#;
        let params: [&dyn Param; 4] = [space_id, user_id, &bot, &servers];
        let lost = tx.rows(sql, &params).await?;
        let lost = lost.iter().map(|row| {
            let server = row.try_get(0)?;
            Ok(Lost { bot, server })
        });
        let lost = lost.collect::<Result<Vec<_>, Error>>()?;
        let events = reopen(call, &tx, &lost).await?;
        let sql = r#"DELETE FROM "bot_mcp_servers" WHERE "spaceId" = $1 AND "userId" = $2 AND "botId" = $3"#;
        tx.execute(sql, &[space_id, user_id, &bot]).await?;
        let ids = servers.iter().map(|_| row_id::create());
        let ids = ids.collect::<Result<Vec<_>, _>>()?;
        let sql = r#"INSERT INTO "bot_mcp_servers"
                ("id", "spaceId", "userId", "botId", "serverId", "allowAllTools", "allowedTools", "createdAt", "updatedAt")
            SELECT given."id", $1, $2, $3, given."server", (given."one" ->> 'allowAllTools')::boolean,
                given."one" -> 'allowedTools', $7, $7
            FROM unnest($4::text[], $5::text[]) WITH ORDINALITY AS made("id", "server", "at")
                CROSS JOIN LATERAL (SELECT made."id", made."server", $6::jsonb -> (made."at" - 1)::int AS "one") AS given"#;
        let now = Timestamp::now();
        let params: [&dyn Param; 7] = [space_id, user_id, &bot, &ids, &servers, &tools, &now];
        tx.execute(sql, &params).await?;
        let shown = rows(&tx, actor, r#"own."botId" = $3"#, &[&bot]).await?;
        tx.commit().await?;
        Ok((events, shown))
    });
    let (events, shown) = replaced.await?;
    tell(call, &events);
    Ok(shown.into())
}

/// Leaves the server with exactly these of the member's bots. The cards of a bot that loses it ask
/// again. Archived bots are not offered to choose from: they keep what they have, and gain nothing.
pub async fn choose(
    call: &Call,
    tx: &Transaction,
    server: &str,
    asked: &[String],
) -> Result<Vec<super::cards::Told>, Error> {
    let actor = &call.actor;
    let Actor { user_id, space_id } = actor;
    let sql =
        r#"SELECT "id", "archivedAt" IS NULL FROM "bots" WHERE "spaceId" = $1 AND "id" = ANY($2)"#;
    let bots = tx.rows(sql, &[space_id, &asked]).await?;
    if bots.len() != asked.len() {
        return Err(Error::Missing);
    }
    let mut chosen: Vec<String> = Vec::with_capacity(bots.len());
    for row in &bots {
        let bot: String = row.try_get(0)?;
        assert_editable(tx, actor, &bot).await?;
        if row.try_get(1)? {
            chosen.push(bot);
        }
    }
    let sql = format!(
        r#"SELECT own."botId" FROM "bot_mcp_servers" AS own WHERE own."spaceId" = $1 AND own."userId" = $2
            AND own."serverId" = $3 AND own."botId" <> ALL($4) AND {ACTIVE_BOT}"#
    );
    let params: [&dyn Param; 4] = [space_id, user_id, &server, &asked];
    let lost = tx.rows(&sql, &params).await?;
    let lost = lost.iter().map(|row| Ok(row.try_get(0)?));
    let lost = lost.collect::<Result<Vec<String>, Error>>()?;
    let cards: Vec<Lost> = lost.iter().map(|bot| Lost { bot, server }).collect();
    let events = reopen(call, tx, &cards).await?;
    let sql = r#"DELETE FROM "bot_mcp_servers"
        WHERE "spaceId" = $1 AND "userId" = $2 AND "serverId" = $3 AND "botId" = ANY($4)"#;
    let params: [&dyn Param; 4] = [space_id, user_id, &server, &lost];
    tx.execute(sql, &params).await?;
    let ids = chosen.iter().map(|_| row_id::create());
    let ids = ids.collect::<Result<Vec<_>, _>>()?;
    let sql = r#"INSERT INTO "bot_mcp_servers" ("id", "spaceId", "userId", "botId", "serverId", "createdAt", "updatedAt")
        SELECT made."id", $1, $2, made."bot", $3, $6, $6 FROM unnest($4::text[], $5::text[]) AS made("id", "bot")
        ON CONFLICT DO NOTHING"#;
    let now = Timestamp::now();
    let params: [&dyn Param; 6] = [space_id, user_id, &server, &ids, &chosen, &now];
    tx.execute(sql, &params).await?;
    Ok(events)
}

/// Says which of the member's bots use one of their servers: all of them, or only these.
pub async fn set_bots(call: &Call, input: &Value) -> Result<Value, Error> {
    let actor = &call.actor;
    let id = given(input, "id");
    let every = input.at("allBots").is_truthy();
    let asked = input.at("botIds").as_array().unwrap_or_default();
    let mut known = HashSet::new();
    let asked = asked.iter().filter_map(Value::as_str);
    let asked: Vec<String> = asked
        .filter(|bot| known.insert(*bot))
        .map(str::to_owned)
        .collect();
    let set = retry_conflicts(async || {
        let tx = call.db.begin(locking()).await?;
        lock_assignments(&tx, actor).await?;
        let sql = format!(
            r#"UPDATE "mcp_servers" AS item SET "allBots" = $4, "updatedAt" = $5 WHERE item."id" = $3 AND {}"#,
            own_server("item")
        );
        let now = Timestamp::now();
        let params: [&dyn Param; 5] = [&actor.space_id, &actor.user_id, &id, &every, &now];
        if tx.execute(&sql, &params).await? == 0 {
            return Err(Error::Missing);
        }
        // Where all of them use it their choice stays as it was, for when only some do again.
        let events = match every {
            true => Vec::new(),
            false => choose(call, &tx, id, &asked).await?,
        };
        let condition = format!(r#"own."serverId" = $3 AND {ACTIVE_BOT}"#);
        let assigned = rows(&tx, actor, &condition, &[&id]).await?;
        let server = Server::all(&tx, r#"item."id" = $1"#, &[&id]).await?;
        let server = server.into_iter().next().ok_or(Error::Missing)?;
        tx.commit().await?;
        Ok((events, assigned, server))
    });
    let (events, assigned, server) = set.await?;
    tell(call, &events);
    let sign_in = SignIn::of_server(call, &server).await?;
    let organization = managed(&call.db, actor).await?;
    let server = server.shown(call, &sign_in, organization.as_deref());
    let shown = [
        ("server", Value::from(server)),
        ("assignments", assigned.into()),
    ];
    Ok(shown.into_iter().collect::<Object>().into())
}
