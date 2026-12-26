//! Routines. Watching something and reading a connected app's events are still the TypeScript API's.

use std::collections::HashMap;

use rakazo_contract::value::{Object, Value};
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::{given, ok, space_owner};
use crate::auth::session::Actor;
use crate::bots;
use crate::roster::ACTIVE;
use crate::routines::from_page::Asked;
use crate::routines::{Owner, Routine, change, create, history, press, views, visible};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::runs::stop::{Part, stop_now};

pub const PROCEDURES: [(&str, Handler); 9] = procedures![
    "routines/create" => create,
    "routines/history" => history,
    "routines/list" => list,
    "routines/listForMentions" => list_for_mentions,
    "routines/remove" => remove,
    "routines/runFromPage" => run_from_page,
    "routines/stopRun" => stop_run,
    "routines/testRun" => test_run,
    "routines/update" => update,
];

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    create::create(&call, &input).await
}

async fn history(call: Call, input: Value) -> Result<Value, Error> {
    history::read(&call, &input).await
}

/// The bot's routines, and as they are shown.
async fn shown(call: &Call, bot: &Owner) -> Result<(Vec<Routine>, Vec<Object>), Error> {
    let routines = Routine::of(call, std::slice::from_ref(&bot.id)).await?;
    let owners = HashMap::from([(bot.id.clone(), bot.user_id.clone())]);
    let views = views::all(call, &routines, &owners).await?;
    Ok((routines, views))
}

pub(super) async fn of_bot(call: &Call, bot: &str) -> Result<Value, Error> {
    let (_, views) = shown(call, &Owner::get(call, bot).await?).await?;
    Ok(views
        .into_iter()
        .map(Value::from)
        .collect::<Vec<_>>()
        .into())
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    let bot = Owner::get(&call, given(&input, "botId")).await?;
    let (routines, mut views) = shown(&call, &bot).await?;
    if input.at("includeActiveRuns").is_truthy() && !routines.is_empty() {
        let ids: Vec<String> = routines.iter().map(|routine| routine.id.clone()).collect();
        let sql = format!(
            r#"SELECT DISTINCT ON (run."routineId") run."routineId", run."id" FROM "runs" AS run
            JOIN "threads" AS thread ON thread."id" = run."threadId"
            WHERE run."spaceId" = $1 AND run."botId" = $2 AND run."routineId" = ANY($3) AND run."status" IN {ACTIVE}
                AND (thread."memberUserId" IS NULL OR thread."memberUserId" = $4)
            ORDER BY run."routineId", run."createdAt" DESC, run."id" DESC"#
        );
        let actor = &call.actor;
        let params: [&dyn Param; 4] = [&actor.space_id, &bot.id, &ids, &actor.user_id];
        let rows = call.db.rows(&sql, &params).await?;
        let runs = rows
            .iter()
            .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
        let runs: HashMap<String, String> = runs.collect::<Result<_, Error>>()?;
        for (view, routine) in views.iter_mut().zip(&routines) {
            if let Some(run) = runs.get(&routine.id) {
                view.insert("activeRunId", run.as_str());
            }
        }
    }
    Ok(views
        .into_iter()
        .map(Value::from)
        .collect::<Vec<_>>()
        .into())
}

async fn list_for_mentions(call: Call, input: Value) -> Result<Value, Error> {
    let asked = create::texts(input.at("botIds")).unwrap_or_default();
    let owner = space_owner(&call).await?;
    let sql = format!(
        r#"SELECT bot."id", bot."userId" FROM "bots" AS bot
        WHERE bot."id" = ANY($1) AND bot."spaceId" = $2 AND bot."archivedAt" IS NULL AND ($4 OR {})"#,
        bots::visible("bot", "$3")
    );
    let actor = &call.actor;
    let params: [&dyn Param; 4] = [&asked, &actor.space_id, &actor.user_id, &owner];
    let rows = call.db.rows(&sql, &params).await?;
    let bots = rows
        .iter()
        .map(|row| Ok((row.try_get(0)?, row.try_get(1)?)));
    let bots: Vec<(String, String)> = bots.collect::<Result<_, Error>>()?;
    let ids: Vec<String> = bots.iter().map(|(id, _)| id.clone()).collect();
    let routines = Routine::of(&call, &ids).await?;
    let owners: HashMap<String, String> = bots.into_iter().collect();
    let views = views::all(&call, &routines, &owners).await?;
    let mut of_bots: HashMap<&str, Vec<Value>> = HashMap::new();
    for (routine, view) in routines.iter().zip(views) {
        let of_bot = of_bots.entry(routine.bot_id.as_str()).or_default();
        of_bot.push(view.into());
    }
    let answer = ids.iter().map(|id| {
        let routines = of_bots.remove(id.as_str()).unwrap_or_default();
        let own = [
            ("botId", Value::from(id.as_str())),
            ("routines", routines.into()),
        ];
        Value::from(Object::from_iter(own))
    });
    Ok(answer.collect::<Vec<_>>().into())
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    change::remove(&call, given(&input, "routineId")).await?;
    Ok(ok())
}

async fn update(call: Call, input: Value) -> Result<Value, Error> {
    change::update(&call, &input).await
}

async fn test_run(call: Call, input: Value) -> Result<Value, Error> {
    let key = input.at("clientNonce").as_str();
    press::run(&call, given(&input, "routineId"), key, None).await
}

async fn run_from_page(call: Call, input: Value) -> Result<Value, Error> {
    let key = format!("page-action:{}", given(&input, "clientNonce"));
    let page = Asked::read(&input);
    press::run(&call, given(&input, "routineId"), Some(&key), Some(page)).await
}

/// Stops a run of a routine, if it still goes on.
async fn stop_run(call: Call, input: Value) -> Result<Value, Error> {
    let bot = bots::get(&call, given(&input, "botId")).await?;
    let (run, routine) = (given(&input, "runId"), given(&input, "routineId"));
    let sql = format!(
        r#"SELECT run."threadId" FROM "runs" AS run JOIN "routines" AS routine ON routine."id" = run."routineId"
            JOIN "threads" AS thread ON thread."id" = run."threadId"
        WHERE run."id" = $1 AND run."routineId" = $2 AND run."botId" = $3 AND run."spaceId" = $4
            AND (thread."memberUserId" IS NULL OR thread."memberUserId" = $5) AND {}"#,
        visible("$5")
    );
    let Actor { user_id, space_id } = &call.actor;
    let params: [&dyn Param; 5] = [&run, &routine, &bot.id, space_id, user_id];
    if let Some(found) = call.db.first(&sql, &params).await? {
        stop_now(&call, found.try_get(0)?, Part::Routine(run, routine)).await?;
    }
    Ok(ok())
}
