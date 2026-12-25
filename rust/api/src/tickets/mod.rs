//! Tickets and the bots that work on them. Mirrors
//! `packages/adapters/src/tasks/{ticket-tools,ticket-changes,ticket-wake}.ts`.

mod wake_prompt;

use rakazo_contract::value::Value;
use rakazo_db::Row;
use rakazo_db::columns::Columns;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::text::stored_name;
use rakazo_db::value::{Name, Param, Timestamp};

use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::{self, Queued};

pub const STATUSES: [&str; 6] = ["todo", "doing", "review", "blocked", "done", "closed"];
/// `done` waits for someone to look at it and `closed` is final, so both say when it was completed.
const COMPLETED: [&str; 2] = ["done", "closed"];

/// The columns of a ticket as they are shown, and the bot it is with.
pub const COLUMNS: &str = r#""id", "boardId", "spaceId", "number", "title", "description", "status",
    "priority", "assigneeBotId", "createdByBotId", "createdByUserId", "createdAt", "updatedAt",
    "completedAt", "archivedAt""#;

/// A new ticket for one of the person's own bots, which starts on it.
pub async fn create(call: &Call, board: &str, bot: &str, input: &Value) -> Result<Row, Error> {
    let tx = call.db.begin(Options::default()).await?;
    let now = Timestamp::now();
    // Counted on the board's own row, so tickets made at once get numbers of their own.
    let sql = r#"UPDATE "boards" SET "nextNumber" = "nextNumber" + 1, "updatedAt" = $2 WHERE "id" = $1
        RETURNING "nextNumber" - 1"#;
    let number = tx.first(sql, &[&board, &now]).await?;
    let number: i32 = number.ok_or(Error::Missing)?.try_get(0)?;
    let sql = format!(
        r#"INSERT INTO "tickets" ("id", "boardId", "spaceId", "number", "title", "description", "priority",
                "assigneeBotId", "createdByUserId", "createdAt", "updatedAt")
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $10) RETURNING {COLUMNS}"#
    );
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let (id, title) = (row_id::create()?, Name(given(input, "title")));
    let (description, priority) = (input.at("description").as_str(), given(input, "priority"));
    let params: [&dyn Param; 10] = [
        &id,
        &board,
        space,
        &number,
        &title,
        &description,
        &priority,
        &bot,
        user,
        &now,
    ];
    let row = tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
    tx.commit().await?;
    changed(call);
    wake(call, &id, bot).await?;
    Ok(row)
}

/// Changes what is given. A bot it now is with starts on it, as does one's own bot when the ticket
/// comes back from the archive. Nothing when the board has no such ticket.
pub async fn update(call: &Call, board: &str, input: &Value) -> Result<Option<Row>, Error> {
    let (space, id) = (&call.actor.space_id, given(input, "id"));
    let tx: Transaction = call.db.begin(Options::default()).await?;
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "tickets" WHERE "id" = $1 AND "spaceId" = $2 AND "boardId" = $3 FOR UPDATE"#
    );
    let Some(current) = tx.first(&sql, &[&id, space, &board]).await? else {
        return Ok(None);
    };
    let (held, completed, archived): (Option<String>, Option<Timestamp>, Option<Timestamp>) = (
        current.try_get(8)?,
        current.try_get(13)?,
        current.try_get(14)?,
    );
    let now = Timestamp::now();
    let mut to = Columns::default();
    if let Some(title) = input.at("title").as_str() {
        to.set("title", stored_name(title).into_owned());
    }
    if !input.at("description").is_undefined() {
        to.set(
            "description",
            input.at("description").as_str().map(str::to_owned),
        );
    }
    if !input.at("priority").is_undefined() {
        let priority = input.at("priority").as_str().unwrap_or("normal");
        to.set("priority", priority.to_owned());
    }
    if let Some(bot) = input.at("assigneeBotId").as_str() {
        to.set("assigneeBotId", bot.to_owned());
    }
    if let Value::Bool(away) = input.at("archived") {
        to.set("archivedAt", away.then_some(archived.unwrap_or(now)));
    }
    if let Some(status) = input.at("status").as_str() {
        let done = COMPLETED.contains(&status);
        to.set("status", status.to_owned());
        to.set("completedAt", done.then_some(completed.unwrap_or(now)));
    }
    let row = if to.is_empty() {
        current
    } else {
        to.set("updatedAt", now);
        let sql = format!(
            r#"UPDATE "tickets" SET {} WHERE "id" = $1 RETURNING {COLUMNS}"#,
            to.assigned(2)
        );
        let id: &dyn Param = &id;
        let params: Vec<&dyn Param> = std::iter::once(id).chain(to.params()).collect();
        tx.first(&sql, &params).await?.ok_or(Error::Missing)?
    };
    tx.commit().await?;
    changed(call);
    let (bot, away): (Option<String>, Option<Timestamp>) = (row.try_get(8)?, row.try_get(14)?);
    if let Some(bot) = bot.filter(|_| away.is_none()) {
        let given_to = held.as_deref() != Some(&bot);
        let restored = archived.is_some();
        if given_to || (restored && is_own(call, &bot).await?) {
            wake(call, id, &bot).await?;
        }
    }
    Ok(Some(row))
}

fn changed(call: &Call) {
    let signals = &call.services.signals;
    signals.space_changed(&call.actor.space_id, "board");
}

/// Whether the bot is one of the person's own and still works. Getting a ticket starts a bot, and
/// it runs as its owner, so nobody gives one to another person's bot.
pub async fn is_own(call: &Call, bot: &str) -> Result<bool, Error> {
    let sql = r#"SELECT 1 FROM "bots"
        WHERE "id" = $1 AND "spaceId" = $2 AND "userId" = $3 AND "archivedAt" IS NULL"#;
    let of = &call.actor;
    let params: [&dyn Param; 3] = [&bot, &of.space_id, &of.user_id];
    Ok(call.db.first(sql, &params).await?.is_some())
}

/// Has the bot start on an open ticket that is with it, without a message in the chat.
async fn wake(call: &Call, ticket: &str, bot: &str) -> Result<(), Error> {
    let space = &call.actor.space_id;
    let tx = call.db.begin(Options::default()).await?;
    let sql = r#"SELECT ticket."status", board."ticketPrefix" || '-' || ticket."number", thread."id",
            bot."userId", owner."labs"
        FROM "tickets" AS ticket JOIN "boards" AS board ON board."id" = ticket."boardId"
        JOIN "bots" AS bot ON bot."id" = $3 AND bot."spaceId" = $2 AND bot."archivedAt" IS NULL
        JOIN "threads" AS thread ON thread."botId" = bot."id"
        JOIN "user" AS owner ON owner."id" = bot."userId"
        WHERE ticket."id" = $1 AND ticket."spaceId" = $2 AND ticket."assigneeBotId" = $3
            AND ticket."archivedAt" IS NULL"#;
    let Some(row) = tx.first(sql, &[&ticket, space, &bot]).await? else {
        return Ok(());
    };
    let (status, name): (String, String) = (row.try_get(0)?, row.try_get(1)?);
    let (thread, user): (String, String) = (row.try_get(2)?, row.try_get(3)?);
    let labs: Vec<String> = row.try_get(4)?;
    let status = status.as_str();
    let open = STATUSES.contains(&status) && !COMPLETED.contains(&status);
    if !open || !call.services.labs.on(&labs).contains(&"board") {
        return Ok(());
    }
    let run = Queued {
        bot,
        thread: &thread,
        user: &user,
        trigger: "tickets",
        prompt: wake_prompt::wake(&name),
    };
    let run = run.record(call, &tx).await?;
    tx.commit().await?;
    runs::wake(call, &run).await;
    Ok(())
}
