//! A new person's first steps. Mirrors parts of `apps/api/src/routes/onboarding.ts` and
//! `account/onboarding-checklist.ts`. `Rpc::is_ported` leaves the rewards of a server where
//! organizations pay to the TypeScript API.

use rakazo_contract::value::{Object, Value};
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::{given, ok};
use crate::integrations::{install_in, server_in};
use crate::onboarding::{self, connected, first_bot};
use crate::organizations::item_in;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 8] = procedures![
    "onboarding/appConnected" => app_connected,
    "onboarding/checklist" => checklist,
    "onboarding/choose" => choose,
    "onboarding/dismissFocus" => dismiss_focus,
    "onboarding/firstBot" => first_bot,
    "onboarding/promptFocus" => prompt_focus,
    "onboarding/signupSurvey" => signup_survey,
    "onboarding/start" => start,
];

/// How long after signing up, in milliseconds, the checklist shows.
const WINDOW: i64 = 30 * 24 * 60 * 60 * 1000;
/// Accounts made before 2026-12-09T12:37Z came before the checklist.
const LAUNCHED: Timestamp = Timestamp(1_796_819_820_000);

async fn signup_survey(call: Call, input: Value) -> Result<Value, Error> {
    let answer = |name: &str| input.at(name).as_str().filter(|answer| !answer.is_empty());
    let team = matches!(answer("use"), Some("work" | "both"));
    let sql = r#"INSERT INTO "signup_surveys" ("userId", "reason", "use", "teamSize", "source", "createdAt")
        VALUES ($1, $2, $3, $4, $5, $6)
        ON CONFLICT ("userId") DO UPDATE SET "reason" = EXCLUDED."reason", "use" = EXCLUDED."use",
            "teamSize" = EXCLUDED."teamSize", "source" = EXCLUDED."source""#;
    let params: [&dyn Param; 6] = [
        &call.actor.user_id,
        &answer("reason"),
        &answer("use"),
        &answer("teamSize").filter(|_| team),
        &answer("source"),
        &Timestamp::now(),
    ];
    call.db.execute(sql, &params).await?;
    Ok(ok())
}

async fn first_bot(call: Call, _: Value) -> Result<Value, Error> {
    let bot = first_bot::ensure(&call).await?;
    Ok(Object::from_iter([("botId", Value::from(bot))]).into())
}

async fn start(call: Call, input: Value) -> Result<Value, Error> {
    let first = onboarding::start(&call, &input).await?;
    Ok(Object::from_iter([("ok", true), ("firstBot", first)]).into())
}

async fn prompt_focus(call: Call, input: Value) -> Result<Value, Error> {
    onboarding::prompt_focus(&call, &input).await?;
    Ok(ok())
}

async fn choose(call: Call, input: Value) -> Result<Value, Error> {
    onboarding::choose_focus(&call, &input, given(&input, "optionId")).await?;
    Ok(ok())
}

async fn dismiss_focus(call: Call, input: Value) -> Result<Value, Error> {
    onboarding::dismiss_focus(&call, &input).await?;
    Ok(ok())
}

async fn app_connected(call: Call, input: Value) -> Result<Value, Error> {
    connected::mark(&call, &input, None).await?;
    Ok(ok())
}

fn answer(steps: Option<Vec<Value>>) -> Value {
    let answer = [
        ("eligible", steps.is_some().into()),
        ("creditsEnabled", false.into()),
        ("totalRewardCents", 0.into()),
        ("earnedRewardCents", 0.into()),
        ("steps", Value::Array(steps.unwrap_or_default())),
    ];
    answer.into_iter().collect::<Object>().into()
}

/// What a new person has done so far, shown in the Space they started with.
async fn checklist(call: Call, _: Value) -> Result<Value, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let sql = r#"SELECT person."createdAt" FROM "user" AS person, "spaces" AS space
        WHERE person."id" = $1 AND space."id" = $2 AND space."isDefault" AND space."createdByUserId" = $1"#;
    let row = call.db.first(sql, &[user, space]).await?;
    let since: Option<Timestamp> = row.map(|row| row.try_get(0)).transpose()?;
    let recent = |since: &Timestamp| *since >= LAUNCHED && Timestamp::now().0 - since.0 <= WINDOW;
    if !since.as_ref().is_some_and(recent) {
        return Ok(answer(None));
    }
    let shared = item_in("item", "$1", "$2");
    let (installs, servers) = (install_in("item"), server_in("item"));
    let sql = format!(
        r#"SELECT
            EXISTS (SELECT 1 FROM "messages" AS message JOIN "threads" AS thread ON thread."id" = message."threadId"
                WHERE message."role" = 'user' AND message."authorUserId" = $2 AND thread."spaceId" = $1),
            EXISTS (SELECT 1 FROM "connections" AS item WHERE item."status" = 'connected'
                AND (item."spaceId" = $1 AND item."userId" = $2 OR {shared}))
            OR EXISTS (SELECT 1 FROM "capability_installs" AS item
                WHERE item."kind" IN ('mcp', 'api', 'graphql', 'connection') AND {installs})
            OR EXISTS (SELECT 1 FROM "mcp_servers" AS item WHERE item."enabled" AND item."healthStatus" = 'ok'
                AND {servers})
            OR EXISTS (SELECT 1 FROM "messaging_identities" WHERE "spaceId" = $1 AND "userId" = $2)
            OR EXISTS (SELECT 1 FROM "messaging_installations" AS install JOIN "bots" AS bot ON bot."id" = install."botId"
                WHERE install."spaceId" = $1 AND bot."archivedAt" IS NULL),
            EXISTS (SELECT 1 FROM "routines" WHERE "spaceId" = $1 AND "userId" = $2),
            (SELECT count(*) FROM "bots" WHERE "spaceId" = $1 AND "userId" = $2) >= 2"#
    );
    let row = call.db.first(&sql, &[space, user]).await?;
    let done = |row: &Row| {
        let steps = [
            "first_message",
            "connect_app",
            "create_routine",
            "second_bot",
        ];
        let steps = steps.into_iter().enumerate().map(|(index, id)| {
            let step: Object = [
                ("id", Value::from(id)),
                ("completed", row.try_get::<_, bool>(index)?.into()),
                ("rewardCents", 0.into()),
            ]
            .into_iter()
            .collect();
            Ok(step.into())
        });
        steps.collect::<Result<Vec<Value>, Error>>()
    };
    Ok(answer(row.as_ref().map(done).transpose()?))
}
