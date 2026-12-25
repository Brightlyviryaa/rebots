//! Ends runs that a newer message takes the place of. Mirrors `cancelSupersededQueuedRuns` in
//! `apps/api/src/threads/send-receipt.ts`.

use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::ended;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Cancels what people asked these bots in the chat and no worker took yet, but for `kept`.
pub async fn cancel(
    call: &Call,
    tx: &Transaction,
    thread: &str,
    bots: &[String],
    kept: &[String],
) -> Result<(), Error> {
    // A worker may take one at the same time: that one goes on.
    let sql = r#"UPDATE "runs" AS run SET "status" = 'cancelled', "completedAt" = $4, "updatedAt" = $4
        WHERE run."threadId" = $1 AND run."botId" = ANY($2) AND run."status" = 'queued' AND run."id" <> ALL($3)
            AND (run."trigger" = 'reaction' OR run."trigger" = 'user' AND EXISTS (SELECT 1 FROM "messages" AS source
                WHERE source."id" = run."sourceMessageId" AND source."role" = 'user'))
        RETURNING run."id", run."taskId""#;
    let now = Timestamp::now();
    let params: [&dyn Param; 4] = [&thread, &bots, &kept, &now];
    let (mut runs, mut tasks) = (Vec::<String>::new(), Vec::<String>::new());
    for row in tx.rows(sql, &params).await? {
        runs.push(row.try_get(0)?);
        tasks.push(row.try_get(1)?);
    }
    if runs.is_empty() {
        return Ok(());
    }
    ended::clear(call, tx, &runs).await?;
    let sql = r#"UPDATE "tasks" SET "status" = 'cancelled', "updatedAt" = $2 WHERE "id" = ANY($1)"#;
    tx.execute(sql, &[&tasks, &now]).await?;
    Ok(())
}
