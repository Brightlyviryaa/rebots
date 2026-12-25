//! The Space's ticket board. Mirrors `apps/api/src/routes/boards.ts` and
//! `packages/db/src/artifacts/board.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::trim;
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::{Name, Param, Timestamp};
use rakazo_db::{Row, row_id};

use super::{given, holding, moment, text};
use crate::bots;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::tickets::{self, COLUMNS, STATUSES};

pub const PROCEDURES: [(&str, Handler); 10] = procedures![
    "boards/list" => list,
    "boards/get" => get,
    "boards/rename" => rename,
    "tickets/list" => tickets,
    "tickets/get" => ticket,
    "tickets/comment" => comment,
    "tickets/comments" => comments,
    "tickets/create" => create,
    "tickets/move" => change,
    "tickets/update" => change,
];

const PRIORITIES: [&str; 4] = ["low", "normal", "high", "urgent"];

const BOARD: &str =
    r#""id", "spaceId", "name", "ticketPrefix", "createdAt", "updatedAt", "nextNumber""#;

fn refused(message: &str) -> Error {
    ClientError::new(Kind::BadRequest, message).into()
}

struct Board {
    id: String,
    prefix: String,
    /// The number the next ticket gets.
    next: i32,
    shown: Value,
}

fn board(row: &Row) -> Result<Board, Error> {
    let shown: Object = [
        ("id", text(row, 0)?),
        ("spaceId", text(row, 1)?),
        ("name", text(row, 2)?),
        ("ticketPrefix", text(row, 3)?),
        ("createdAt", moment(row, 4)?),
        ("updatedAt", moment(row, 5)?),
    ]
    .into_iter()
    .collect();
    Ok(Board {
        id: row.try_get(0)?,
        prefix: row.try_get(3)?,
        next: row.try_get(6)?,
        shown: shown.into(),
    })
}

/// The Space's board, made when it is first opened.
async fn own(call: &Call) -> Result<Board, Error> {
    let space = &call.actor.space_id;
    let find = format!(r#"SELECT {BOARD} FROM "boards" WHERE "spaceId" = $1"#);
    if let Some(row) = call.db.first(&find, &[space]).await? {
        return board(&row);
    }
    let sql = r#"SELECT "name" FROM "spaces" WHERE "id" = $1"#;
    let named = call.db.first(sql, &[space]).await?;
    let named: Option<String> = named.map(|row| row.try_get(0)).transpose()?;
    let named = named.as_deref().map(trim).filter(|name| !name.is_empty());
    // Another first opening may win, and then this finds its board.
    let sql = r#"INSERT INTO "boards" ("id", "spaceId", "name", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $4) ON CONFLICT DO NOTHING"#;
    let name = Name(named.unwrap_or("Board"));
    let params: [&dyn Param; 4] = [&row_id::create()?, space, &name, &Timestamp::now()];
    call.db.execute(sql, &params).await?;
    let row = call.db.first(&find, &[space]).await?;
    board(&row.ok_or(Error::Missing)?)
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    own(&call).await?;
    let sql =
        format!(r#"SELECT {BOARD} FROM "boards" WHERE "spaceId" = $1 ORDER BY "createdAt", "id""#);
    let rows = call.db.rows(&sql, &[&call.actor.space_id]).await?;
    let boards = rows.iter().map(|row| Ok(board(row)?.shown));
    Ok(boards.collect::<Result<Vec<_>, Error>>()?.into())
}

async fn get(call: Call, _: Value) -> Result<Value, Error> {
    Ok(own(&call).await?.shown)
}

async fn rename(call: Call, input: Value) -> Result<Value, Error> {
    let own = own(&call).await?;
    let name = input.at("name").as_str().map(Name);
    let prefix = input.at("ticketPrefix").as_str().map(str::to_uppercase);
    let prefix = prefix.filter(|prefix| *prefix != own.prefix);
    if name.is_none() && prefix.is_none() {
        return Ok(own.shown);
    }
    // A ticket's name starts with the prefix, so it is fixed once there is a ticket. The counter
    // says so too for one being added now, whose row this statement may not see yet.
    let sql = format!(
        r#"UPDATE "boards" AS board SET "name" = COALESCE($2, "name"),
            "ticketPrefix" = COALESCE($3, "ticketPrefix"), "updatedAt" = $4
        WHERE "id" = $1 AND ($3::text IS NULL OR ("nextNumber" = $5
            AND NOT EXISTS (SELECT 1 FROM "tickets" WHERE "boardId" = board."id")))
        RETURNING {BOARD}"#
    );
    let params: [&dyn Param; 5] = [&own.id, &name, &prefix, &Timestamp::now(), &own.next];
    match call.db.first(&sql, &params).await? {
        Some(row) => Ok(board(&row)?.shown),
        None => Err(refused(
            "Cannot change the ticket prefix once tickets exist.",
        )),
    }
}

/// A word this release knows, or what stands for the others.
fn known(row: &Row, index: usize, words: &[&str], fallback: &str) -> Result<Value, Error> {
    let word: Option<String> = row.try_get(index)?;
    let word = word.filter(|word| words.contains(&word.as_str()));
    Ok(word.unwrap_or_else(|| fallback.to_owned()).into())
}

fn shown(row: &Row, prefix: &str) -> Result<Value, Error> {
    let number: i32 = row.try_get(3)?;
    let priority: Option<String> = row.try_get(7)?;
    let priority = priority.as_deref().map(trim);
    let priority = priority.filter(|priority| PRIORITIES.contains(priority));
    let shown: Object = [
        ("id", text(row, 0)?),
        ("boardId", text(row, 1)?),
        ("spaceId", text(row, 2)?),
        ("number", number.into()),
        ("ref", format!("{prefix}-{number}").into()),
        ("title", text(row, 4)?),
        ("description", text(row, 5)?),
        ("status", known(row, 6, &STATUSES, "todo")?),
        ("priority", priority.unwrap_or("normal").into()),
        ("assigneeBotId", text(row, 8)?),
        ("createdByBotId", text(row, 9)?),
        ("createdByUserId", text(row, 10)?),
        ("createdAt", moment(row, 11)?),
        ("updatedAt", moment(row, 12)?),
        ("completedAt", moment(row, 13)?),
        ("archivedAt", moment(row, 14)?),
    ]
    .into_iter()
    .collect();
    Ok(shown.into())
}

/// The board the input names, where that is not the Space's own.
async fn named(call: &Call, own: &Board, input: &Value) -> Result<Option<Board>, Error> {
    let Some(id) = input.at("boardId").as_str().filter(|id| *id != own.id) else {
        return Ok(None);
    };
    let sql = format!(r#"SELECT {BOARD} FROM "boards" WHERE "id" = $1 AND "spaceId" = $2"#);
    let row = call.db.first(&sql, &[&id, &call.actor.space_id]).await?;
    board(&row.ok_or_else(|| refused("Unknown board."))?).map(Some)
}

/// Refuses a bot the person cannot see, or one that is not their own.
async fn assignee(call: &Call, bot: &str) -> Result<(), Error> {
    bots::get(call, bot).await?;
    if tickets::is_own(call, bot).await? {
        return Ok(());
    }
    Err(refused("Unknown bot."))
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    let board = own(&call).await?;
    named(&call, &board, &input).await?;
    let bot = given(&input, "assigneeBotId");
    assignee(&call, bot).await?;
    let row = tickets::create(&call, &board.id, bot, &input).await?;
    shown(&row, &board.prefix)
}

async fn change(call: Call, input: Value) -> Result<Value, Error> {
    if let Some(bot) = input.at("assigneeBotId").as_str() {
        assignee(&call, bot).await?;
    }
    let board = own(&call).await?;
    let row = tickets::update(&call, &board.id, &input).await?;
    shown(
        &row.ok_or_else(|| refused("Ticket not found."))?,
        &board.prefix,
    )
}

async fn tickets(call: Call, input: Value) -> Result<Value, Error> {
    let mut on = own(&call).await?;
    let space = &call.actor.space_id;
    let given = |key| input.at(key).as_str().filter(|text| !text.is_empty());
    if let Some(named) = named(&call, &on, &input).await? {
        on = named;
    }
    let scope = match input.at("scope").as_str() {
        Some("archived") => r#""archivedAt" IS NOT NULL"#,
        Some("open") => r#""archivedAt" IS NULL AND "status" NOT IN ('done', 'closed')"#,
        _ => r#""archivedAt" IS NULL"#,
    };
    let words = input.at("q").as_str().map(trim);
    let words = words.filter(|words| !words.is_empty()).map(holding);
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "tickets" WHERE "spaceId" = $1 AND "boardId" = $2 AND {scope} AND ($3::text IS NULL OR "status" = $3)
            AND ($4::text IS NULL OR "assigneeBotId" = $4)
            AND ($5::text IS NULL OR "title" ILIKE $5 OR "description" ILIKE $5)
        ORDER BY "updatedAt" DESC, "id" DESC"#
    );
    let (status, assignee) = (given("status"), given("assigneeBotId"));
    let params: [&dyn Param; 5] = [space, &on.id, &status, &assignee, &words];
    let rows = call.db.rows(&sql, &params).await?;
    let tickets = rows.iter().map(|row| shown(row, &on.prefix));
    let tickets = tickets.collect::<Result<Vec<_>, _>>()?;
    let shown: Object = [("tickets", tickets)].into_iter().collect();
    Ok(shown.into())
}

/// The number in a ticket's name, when it is on the board with this prefix.
fn numbered(name: &str, prefix: &str) -> Option<i32> {
    let (own, number) = trim(name).split_once('-')?;
    let word = own.starts_with(|first: char| first.is_ascii_alphabetic())
        && own.bytes().all(|byte| byte.is_ascii_alphanumeric());
    let digits = !number.starts_with('0') && number.bytes().all(|byte| byte.is_ascii_digit());
    let same = own.to_uppercase() == trim(prefix).to_uppercase();
    (word && digits && same).then(|| number.parse().ok())?
}

async fn by_id(call: &Call, board: &Board, id: &str) -> Result<Option<Row>, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "tickets" WHERE "spaceId" = $1 AND "boardId" = $2 AND "id" = $3"#
    );
    let params: [&dyn Param; 3] = [&call.actor.space_id, &board.id, &id];
    Ok(call.db.first(&sql, &params).await?)
}

async fn ticket(call: Call, input: Value) -> Result<Value, Error> {
    let board = own(&call).await?;
    let given = |key| input.at(key).as_str().filter(|text| !text.is_empty());
    let row = match (given("id"), given("ref")) {
        (Some(id), _) => by_id(&call, &board, id).await?,
        (None, name) => {
            let number = name.and_then(|name| numbered(name, &board.prefix));
            let Some(number) = number else {
                return Err(match name {
                    Some(_) => refused("Invalid ticket reference."),
                    None => Error::Missing,
                });
            };
            let sql = format!(
                r#"SELECT {COLUMNS} FROM "tickets" WHERE "spaceId" = $1 AND "boardId" = $2 AND "number" = $3"#
            );
            let params: [&dyn Param; 3] = [&call.actor.space_id, &board.id, &number];
            call.db.first(&sql, &params).await?
        }
    };
    shown(&row.ok_or(Error::Missing)?, &board.prefix)
}

fn shown_comment(row: &Row) -> Result<Value, Error> {
    let shown: Object = [
        ("id", text(row, 0)?),
        ("ticketId", text(row, 1)?),
        ("body", text(row, 2)?),
        ("authorBotId", text(row, 3)?),
        ("authorUserId", text(row, 4)?),
        ("authorName", text(row, 5)?),
        ("createdAt", moment(row, 6)?),
        ("updatedAt", moment(row, 7)?),
    ]
    .into_iter()
    .collect();
    Ok(shown.into())
}

const COMMENT: &str = r#"SELECT comment."id", comment."ticketId", comment."body",
        comment."authorBotId", comment."authorUserId", COALESCE(bot."name", person."name"),
        comment."createdAt", comment."updatedAt"
    FROM comment LEFT JOIN "bots" AS bot ON bot."id" = comment."authorBotId"
    LEFT JOIN "user" AS person ON person."id" = comment."authorUserId""#;

async fn comment(call: Call, input: Value) -> Result<Value, Error> {
    let board = own(&call).await?;
    let id = input.at("ticketId").as_str().unwrap_or_default();
    if by_id(&call, &board, id).await?.is_none() {
        return Err(refused("Ticket not found."));
    }
    let body = input.at("body").as_str().unwrap_or_default();
    let now = Timestamp::now();
    let tx = call.db.begin(Options::default()).await?;
    let sql = format!(
        r#"WITH comment AS (INSERT INTO "ticket_comments" ("id", "ticketId", "spaceId", "authorUserId",
                "body", "createdAt", "updatedAt")
            VALUES ($1, $2, $3, $4, $5, $6, $6) RETURNING *) {COMMENT}"#
    );
    let params: [&dyn Param; 6] = [
        &row_id::create()?,
        &id,
        &call.actor.space_id,
        &call.actor.user_id,
        &body,
        &now,
    ];
    let row = tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
    let sql = r#"UPDATE "tickets" SET "updatedAt" = $2 WHERE "id" = $1"#;
    tx.execute(sql, &[&id, &now]).await?;
    tx.commit().await?;
    let signals = &call.services.signals;
    signals.space_changed(&call.actor.space_id, "board");
    shown_comment(&row)
}

async fn comments(call: Call, input: Value) -> Result<Value, Error> {
    let board = own(&call).await?;
    let id = input.at("ticketId").as_str().unwrap_or_default();
    if by_id(&call, &board, id).await?.is_none() {
        return Err(Error::Missing);
    }
    let sql = format!(
        r#"WITH comment AS (SELECT * FROM "ticket_comments" WHERE "ticketId" = $1 AND "spaceId" = $2)
        {COMMENT} ORDER BY comment."createdAt", comment."id""#
    );
    let rows = call.db.rows(&sql, &[&id, &call.actor.space_id]).await?;
    let comments = rows.iter().map(shown_comment);
    Ok(comments.collect::<Result<Vec<_>, _>>()?.into())
}
