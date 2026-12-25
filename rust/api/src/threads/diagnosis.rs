//! What a person can show others of a run that went wrong. It never holds a provider's text, names
//! people gave, or what tools were given and answered. Mirrors
//! `packages/db/src/runs/run-diagnostics.ts` and `run-timing.ts`.

use rakazo_contract::value::Value;
use rakazo_core::dates::compact;
use rakazo_core::js::safe_integer;
use rakazo_core::runs::errors::normalize;
use rakazo_db::content::RowRef;
use rakazo_db::content::models::EVENT;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::messages::Reader;
use crate::rpc::error::Error;
use crate::stored::{MISMATCH, StoredShape};

/// Tool calls looked at.
const CALLS: usize = 200;
/// Mirrors `POPULAR_MODEL_PROVIDER_IDS`.
const PROVIDERS: [&str; 5] = [
    "openai-codex",
    "anthropic",
    "openai",
    "openrouter",
    "google",
];
const PAYLOAD: StoredShape<'static> = StoredShape {
    table: "events",
    name: "payload",
    shape: "",
};

struct Tool {
    name: String,
    took: f64,
    outcome: String,
}

impl Tool {
    fn read(payload: &Value) -> Option<Self> {
        let took = payload.at("durationMs").as_number()?;
        let outcome = payload.at("outcome").as_str()?;
        let known = matches!(outcome, "succeeded" | "error" | "paused");
        (known && safe_integer(took)? >= 0).then_some(())?;
        Some(Self {
            name: payload.at("name").as_str()?.to_owned(),
            took,
            outcome: outcome.to_owned(),
        })
    }
}

/// The report on the run that answered a message, or on the newest run a person started.
pub async fn report(
    db: &impl Queries,
    reader: &Reader<'_>,
    message: Option<&str>,
) -> Result<Option<String>, Error> {
    let Reader {
        services,
        space,
        thread,
        viewer,
    } = *reader;
    let mut linked: Vec<String> = Vec::new();
    if let Some(message) = message {
        let sql = r#"SELECT "runId" FROM "messages" WHERE "id" = $1 AND "threadId" = $2"#;
        let Some(row) = db.first(sql, &[&message, &thread]).await? else {
            return Ok(None);
        };
        // A message that waits names the run that is busy. Until that is over, only its steering
        // rows name the runs that answer it.
        let sql =
            r#"SELECT "runId" FROM "steering_messages" WHERE "messageId" = $1 AND "userId" = $2"#;
        let steering = db.rows(sql, &[&message, &viewer]).await?;
        let named = if steering.is_empty() {
            vec![row]
        } else {
            steering
        };
        for row in &named {
            let run: Option<String> = row.try_get(0)?;
            linked.extend(run.filter(|run| !run.is_empty()));
        }
    }
    let sql = r#"SELECT run."id", run."status", run."createdAt", run."startedAt", run."completedAt",
            run."firstResponseAt", source."createdAt", run."modelProvider", run."error",
            (SELECT count(*) FROM "attempts" WHERE "runId" = run."id")
        FROM "runs" AS run LEFT JOIN "messages" AS source ON source."id" = run."sourceMessageId"
        WHERE run."userId" = $1 AND run."spaceId" = $2 AND run."threadId" = $3
            AND run."sourceMessageId" IS NOT NULL
            AND run."trigger" IN ('user', 'follow_up', 'reaction', 'messaging')
            AND ($4::text IS NULL OR run."sourceMessageId" = $4 OR run."id" = ANY($5))
        ORDER BY run."createdAt" DESC, run."id" DESC LIMIT 1"#;
    let params: [&dyn Param; 5] = [&viewer, &space, &thread, &message, &linked];
    let Some(row) = db.first(sql, &params).await? else {
        return Ok(None);
    };
    let run: String = row.try_get(0)?;
    let status: String = row.try_get(1)?;
    let created: Timestamp = row.try_get(2)?;
    let started: Option<Timestamp> = row.try_get(3)?;
    let completed: Option<Timestamp> = row.try_get(4)?;
    let answered: Option<Timestamp> = row.try_get(5)?;
    let asked: Option<Timestamp> = row.try_get(6)?;
    let provider: Option<String> = row.try_get(7)?;
    let error: Option<String> = row.try_get(8)?;
    let attempts: i64 = row.try_get(9)?;
    let known = services
        .contract
        .shape("run/status", &status.as_str().into());
    let status = if known.is_ok() { &status } else { "unknown" };
    let mut lines = vec![
        format!("Rakazo · {}", created.iso()),
        format!("Status: {status} · Attempts: {attempts}"),
    ];
    let provider = provider.filter(|provider| PROVIDERS.contains(&provider.as_str()));
    lines.extend(provider.map(|provider| format!("Provider: {provider}")));
    if let Some(error) = error.filter(|error| !error.is_empty()) {
        let error = normalize(&error, Timestamp::now().0);
        let kind = error.kind.map_or("unclassified", |kind| kind.name());
        let status = error.status.filter(|status| *status != 0);
        let status = status.map(|status| format!(" (HTTP {status})"));
        lines.push(format!("Error: {kind}{}", status.unwrap_or_default()));
    }
    let asked = asked.unwrap_or(created);
    // An answer that is not streamed can be written once the run is over, in the same transaction.
    let ended = completed.map(|completed| completed.max(answered.unwrap_or(completed)));
    let between =
        |from: Option<Timestamp>, to: Option<Timestamp>| Some((to?.0 - from?.0).max(0) as f64);
    let waited = between(Some(asked), Some(created)).filter(|waited| *waited > 0.0);
    let spans = [
        ("First response", between(Some(asked), answered)),
        ("Total", between(Some(asked), ended)),
        ("Before run creation", waited),
        ("Waiting to start", between(Some(created), started)),
        ("Execution (including waits)", between(started, ended)),
        (
            "Start to first response",
            between(started, answered).filter(|_| started <= answered),
        ),
    ];
    for (name, span) in spans {
        lines.extend(span.map(|span| format!("{name}: {}", compact(span))));
    }
    let sql = r#"SELECT sum("totalTokens") FROM "usage_records"
        WHERE "spaceId" = $1 AND "userId" = $2 AND "runId" = $3 AND "createdAt" >= $4"#;
    let row = db.first(sql, &[&space, &viewer, &run, &created]).await?;
    let tokens: Option<i64> = row.map_or(Ok(None), |row| row.try_get(0))?;
    lines.extend(tokens.map(|tokens| format!("Tokens: {tokens}")));
    let sql = r#"SELECT "id", "payload" FROM "events"
        WHERE "spaceId" = $1 AND "threadId" = $2 AND "runId" = $3 AND "type" = 'agent.tool.completed'
        ORDER BY "seq" DESC LIMIT $4"#;
    let limit = CALLS as i64 + 1;
    let events = db.rows(sql, &[&space, &thread, &run, &limit]).await?;
    let mut calls = Vec::new();
    for row in events.iter().take(CALLS) {
        let id: String = row.try_get(0)?;
        let at = RowRef {
            id: &id,
            owner: thread,
            space_id: Some(space),
        };
        let vault = services.db.vault();
        let payload = vault.open_json(&EVENT, &at, "payload", row.try_get(1)?);
        let payload: Value = payload.await?.into();
        let call = Tool::read(&payload);
        if call.is_none() && !matches!(payload, Value::Null) {
            PAYLOAD.warn(services, &id, MISMATCH, None);
        }
        calls.extend(call);
    }
    if !calls.is_empty() {
        let sample = if events.len() > CALLS {
            " (latest sample)"
        } else {
            ""
        };
        let failed = calls.iter().filter(|call| call.outcome == "error").count();
        lines.push(format!(
            "Tool calls{sample}: {} · Errors: {failed}",
            calls.len()
        ));
        lines.push("Longest calls (may overlap):".to_owned());
        calls.sort_by(|one, two| two.took.total_cmp(&one.took));
        for call in calls.iter().take(3) {
            let own = services
                .contract
                .shape("tool/name", &call.name.as_str().into());
            let name = if own.is_ok() { &call.name } else { "other" };
            lines.push(format!(
                "{name} · {} · {}",
                compact(call.took),
                call.outcome
            ));
        }
    }
    Ok(Some(lines.join("\n")))
}
