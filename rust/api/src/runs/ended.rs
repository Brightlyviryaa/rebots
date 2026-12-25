//! What a run keeps to go on with, for when it ends. Mirrors `clearEndedRunState` in
//! `packages/db/src/runs/run-secrets.ts` and `run-turn-checkpoint.ts` beside it.

use rakazo_core::js::json_text;
use rakazo_db::content::RowRef;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};
use serde_json::json;

use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::asks::is_open;
use crate::threads::blocks::Blocks;

/// The effect that holds a run's saved turn.
const TURN: &str = "runtime_checkpoint";

/// Drops what these runs of the actor's Space kept: their saved turns, their secrets, and the
/// effects behind cards nobody answered, which no run can settle any more.
pub async fn clear(call: &Call, tx: &Transaction, runs: &[String]) -> Result<(), Error> {
    if runs.is_empty() {
        return Ok(());
    }
    forget_turns(tx, runs).await?;
    let sql = r#"SELECT "id", "threadId", "blocks" FROM "messages" WHERE "runId" = ANY($1) AND "role" = 'bot'"#;
    let mut effects = Vec::new();
    for row in tx.rows(sql, &[&runs]).await? {
        let (id, thread): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        let at = RowRef {
            id: &id,
            owner: &thread,
            space_id: Some(&call.actor.space_id),
        };
        // A block that this release cannot read does not hide the cards beside it.
        let blocks = Blocks::open(&call.services, &at, row.try_get(2)?).await?;
        let cards = blocks.all.iter().filter(|block| is_open(block));
        let of_cards = cards.filter_map(|card| card.at("approvalEffectId").as_str());
        let of_cards = of_cards.filter(|effect| !effect.is_empty());
        effects.extend(of_cards.map(str::to_owned));
    }
    if !effects.is_empty() {
        let sql = r#"UPDATE "external_effects" SET "status" = 'denied', "updatedAt" = $3
            WHERE "id" = ANY($1) AND "runId" = ANY($2) AND "status" = 'intended'"#;
        tx.execute(sql, &[&effects, &runs, &Timestamp::now()])
            .await?;
    }
    forget_secrets(tx, runs).await
}

pub async fn forget_turns(tx: &Transaction, runs: &[String]) -> Result<(), Error> {
    let sql = r#"DELETE FROM "external_effects" WHERE "runId" = ANY($1) AND "kind" = $2 AND "status" = $2"#;
    tx.execute(sql, &[&runs, &TURN]).await?;
    Ok(())
}

/// Drops the answers, logins and codes that only these runs were to use.
pub async fn forget_secrets(tx: &Transaction, runs: &[String]) -> Result<(), Error> {
    let sql = r#"DELETE FROM "secrets" AS secret USING "runs" AS run
        WHERE run."id" = ANY($1) AND secret."userId" = run."userId" AND secret."spaceId" = run."spaceId"
            AND (secret."kind" IN ('run-secret:' || run."id", 'run-code:' || run."id", 'run-code-spent:' || run."id")
                OR starts_with(secret."kind", 'run-login:' || run."id" || ':'))"#;
    tx.execute(sql, &[&runs]).await?;
    Ok(())
}

/// Has a run that greeted its person go on with what they answered, without the turn it saved. What
/// it did outside until now stays known, so it does none of it again.
pub async fn retire_intro(call: &Call, tx: &Transaction, run: &str) -> Result<(), Error> {
    let space = &call.actor.space_id;
    let sql = r#"SELECT "id", "kind", "idempotencyKey" FROM "external_effects"
        WHERE "runId" = $1 AND "spaceId" = $2 AND "kind" <> $3"#;
    let mut done = Vec::new();
    for row in tx.rows(sql, &[&run, space, &TURN]).await? {
        let (id, kind): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        let key: String = row.try_get(2)?;
        done.push(json!({ "id": id, "kind": kind, "idempotencyKey": key }));
    }
    let key = json_text(&[TURN, run]);
    if done.is_empty() {
        let sql = r#"DELETE FROM "external_effects" WHERE "runId" = $1 AND "spaceId" = $2 AND "kind" = $3
            AND "status" = $3 AND "idempotencyKey" = $4"#;
        tx.execute(sql, &[&run, space, &TURN, &key]).await?;
        return Ok(());
    }
    let sql = r#"INSERT INTO "external_effects"
            ("id", "spaceId", "runId", "kind", "status", "idempotencyKey", "request", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $4, $5, $6, $7, $7)
        ON CONFLICT ("idempotencyKey") DO UPDATE SET "request" = $6, "result" = NULL, "updatedAt" = $7"#;
    let request = json!({ "introEffects": done });
    let (id, now) = (row_id::create()?, Timestamp::now());
    let params: [&dyn Param; 7] = [&id, space, &run, &TURN, &key, &request, &now];
    tx.execute(sql, &params).await?;
    Ok(())
}
