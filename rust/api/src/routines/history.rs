//! What a routine did. Mirrors `apps/api/src/routines/routine-runs.ts`.

use std::collections::HashMap;

use rakazo_contract::value::{Object, Value};
use rakazo_core::dates::instant;
use rakazo_core::runs::errors;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::{not_found, visible};
use crate::bots;
use crate::routes::{moment, space_owner, text};
use crate::rpc::Call;
use crate::rpc::error::Error;

const PAGE: usize = 20;

/// The runs of a routine in chats the member may read, the newest first.
pub async fn read(call: &Call, input: &Value) -> Result<Value, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let routine = input.at("routineId").as_str().unwrap_or_default();
    let owner = space_owner(call).await?;
    let sql = format!(
        r#"SELECT routine."botId" FROM "routines" AS routine JOIN "bots" AS bot ON bot."id" = routine."botId"
        WHERE routine."id" = $1 AND routine."spaceId" = $2 AND {} AND bot."archivedAt" IS NULL AND ($4 OR {})"#,
        visible("$3"),
        bots::visible("bot", "$3")
    );
    let params: [&dyn Param; 4] = [&routine, space, user, &owner];
    let bot = call.db.first(&sql, &params).await?;
    let bot = bot.ok_or_else(not_found)?;
    let bot: String = bot.try_get(0)?;

    let before = input.at("before");
    let at = before.at("createdAt").as_str().and_then(instant);
    let (at, id) = (at.map(Timestamp), before.at("id").as_str());
    let limit = input.at("limit").as_number();
    let limit = limit.map_or(PAGE, |limit| limit as usize);
    let sql = r#"SELECT run."id", run."botId", thread."groupId", run."status", run."error", run."createdAt",
            run."startedAt", run."lateSince", run."completedAt"
        FROM "runs" AS run JOIN "threads" AS thread ON thread."id" = run."threadId"
        WHERE run."routineId" = $1 AND run."botId" = $2 AND run."spaceId" = $3
            AND (thread."memberUserId" IS NULL OR thread."memberUserId" = $4)
            AND ($5::timestamp IS NULL OR run."createdAt" < $5 OR run."createdAt" = $5 AND run."id" < $6)
        ORDER BY run."createdAt" DESC, run."id" DESC LIMIT $7"#;
    let asked = limit as i64 + 1;
    let params: [&dyn Param; 7] = [&routine, &bot, space, user, &at, &id, &asked];
    let rows = call.db.rows(sql, &params).await?;
    let runs = rows.get(..limit).unwrap_or(&rows);
    let more = rows.len() > limit;
    let ids = runs.iter().map(|row| row.try_get(0));
    let ids: Vec<String> = ids.collect::<Result<_, _>>()?;

    // A run can end without a word. A link into the chat opens the first message it did post.
    let sql = r#"SELECT DISTINCT ON (message."runId") message."runId", message."id"
        FROM "messages" AS message
        JOIN "runs" AS run ON run."id" = message."runId" AND run."threadId" = message."threadId"
        JOIN "threads" AS thread ON thread."id" = message."threadId"
        WHERE run."id" = ANY($1) AND run."spaceId" = $2 AND thread."spaceId" = $2 AND message."role" = 'bot'
        ORDER BY message."runId", message."seq""#;
    let posted = if ids.is_empty() {
        Vec::new()
    } else {
        call.db.rows(sql, &[&ids, space]).await?
    };
    let posted = posted
        .iter()
        .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
    let posted: HashMap<String, String> = posted.collect::<Result<_, Error>>()?;

    let now = Timestamp::now().0;
    let runs = runs.iter().zip(&ids).map(|(row, id)| {
        let status: String = row.try_get(3)?;
        let error: Option<String> = row.try_get(4)?;
        let error = error.filter(|_| status == "failed");
        let run: Object = [
            ("id", Value::from(id.as_str())),
            ("botId", text(row, 1)?),
            ("groupId", text(row, 2)?),
            ("status", status.into()),
            ("error", errors::shown(error.as_deref(), now).into()),
            ("createdAt", moment(row, 5)?),
            ("startedAt", moment(row, 6)?),
            ("lateSince", moment(row, 7)?),
            ("completedAt", moment(row, 8)?),
            ("messageId", posted.get(id).cloned().into()),
        ]
        .into_iter()
        .collect();
        Ok(Value::from(run))
    });
    let runs = runs.collect::<Result<Vec<_>, Error>>()?;
    let last = runs.last().filter(|_| more).map(|last| {
        let own = ["id", "createdAt"].map(|name| (name, last.at(name).clone()));
        Value::from(Object::from_iter(own))
    });
    let history = [
        ("nextCursor", last.unwrap_or(Value::Null)),
        ("runs", runs.into()),
    ];
    Ok(Object::from_iter(history).into())
}
