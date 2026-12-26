//! Finds a message that was sent before. Mirrors `replayExistingSend` in
//! `apps/api/src/threads/send-receipt.ts`.

use rakazo_db::Row;
use rakazo_db::content::RowRef;
use rakazo_db::content::models::EVENT;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::{Given, Run, Sent};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs;
use crate::threads::messages::Reader;

fn run(row: &Row) -> Result<Run, Error> {
    let status: &str = row.try_get(2)?;
    Ok(Run {
        id: row.try_get(0)?,
        task: row.try_get(1)?,
        is_due: matches!(status, "queued" | "waiting_takeover"),
    })
}

/// The runs that took the message up, as its event says. Nothing where it does not say.
async fn receipt(
    call: &Call,
    reader: &Reader<'_>,
    message: &str,
) -> Result<Option<Vec<String>>, Error> {
    let sql = r#"SELECT "id", "payload" FROM "events" WHERE "threadId" = $1 AND "type" = 'thread.message.created'
        AND "payload" #> ARRAY['messageId'] = to_jsonb($2::text) ORDER BY "seq" DESC LIMIT 1"#;
    let Some(row) = call.db.first(sql, &[&reader.thread, &message]).await? else {
        return Ok(None);
    };
    let id: String = row.try_get(0)?;
    let at = RowRef {
        id: &id,
        owner: reader.thread,
        space_id: Some(reader.space),
    };
    let vault = call.services.db.vault();
    let payload = vault.open_json(&EVENT, &at, "payload", row.try_get(1)?);
    let payload = payload.await?;
    let runs = payload.get("runIds").and_then(|runs| runs.as_array());
    let runs = runs.map(|runs| runs.iter().map(|id| id.as_str().map(str::to_owned)));
    Ok(runs.and_then(Iterator::collect))
}

async fn runs_of(
    call: &Call,
    reader: &Reader<'_>,
    message: &str,
    linked: Option<String>,
) -> Result<Option<Vec<Run>>, Error> {
    let known = receipt(call, reader, message).await?;
    let columns = r#"SELECT "id", "taskId", "status" FROM "runs""#;
    let mut runs = Vec::new();
    if let Some(known) = known.as_ref().filter(|known| !known.is_empty()) {
        let sql = format!(r#"{columns} WHERE "id" = ANY($1)"#);
        let rows = call.db.rows(&sql, &[known]).await?;
        for id in known {
            let mut rows = rows.iter();
            let found = rows.find(|row| row.try_get::<_, &str>(0).is_ok_and(|found| found == id));
            runs.extend(found.map(run).transpose()?);
        }
    }
    if runs.is_empty() {
        let sql = format!(r#"{columns} WHERE "sourceMessageId" = $1 ORDER BY "createdAt", "id""#);
        for row in call.db.rows(&sql, &[&message]).await? {
            runs.push(run(&row)?);
        }
    }
    if let Some(linked) = linked.filter(|id| runs.is_empty() && !id.is_empty()) {
        let sql = format!(r#"{columns} WHERE "id" = $1"#);
        let row = call.db.first(&sql, &[&linked]).await?;
        runs.extend(row.as_ref().map(run).transpose()?);
    }
    // A message that is only for people names no run at all.
    let for_people = known.is_some_and(|known| known.is_empty());
    Ok((for_people || !runs.is_empty()).then_some(runs))
}

/// The message with the nonce, if it was sent. What it waits for is told again.
pub async fn replay(
    call: &Call,
    reader: &Reader<'_>,
    given: &Given,
) -> Result<Option<Sent>, Error> {
    let Some(nonce) = &given.nonce else {
        return Ok(None);
    };
    let sql = r#"SELECT m."id", m."seq", m."runId", EXISTS (SELECT 1 FROM "steering_messages" AS kept
            JOIN "runs" AS run ON run."id" = kept."runId"
            WHERE kept."messageId" = m."id" AND kept."claimedAt" IS NULL AND run."status" = 'waiting_takeover')
        FROM "messages" AS m WHERE m."threadId" = $1 AND m."clientNonce" = $2"#;
    let params: [&dyn Param; 2] = [&reader.thread, nonce];
    let Some(row) = call.db.first(sql, &params).await? else {
        return Ok(None);
    };
    let (message, seq): (String, i32) = (row.try_get(0)?, row.try_get(1)?);
    let Some(mut runs) = runs_of(call, reader, &message, row.try_get(2)?).await? else {
        return Ok(None);
    };
    // Neither what was recorded nor words to a helper say that the person is done at the screen.
    let keeps_screen = given.is_transcript || given.is_for_helper;
    if !keeps_screen && row.try_get(3)? {
        return Err(Error::Elsewhere);
    }
    if keeps_screen {
        let sql =
            r#"SELECT "id" FROM "runs" WHERE "id" = ANY($1) AND "status" = 'waiting_takeover'"#;
        let ids: Vec<_> = runs.iter().map(|run| run.id.clone()).collect();
        for row in call.db.rows(sql, &[&ids]).await? {
            let id: &str = row.try_get(0)?;
            let waiting = runs.iter_mut().filter(|run| run.id == id);
            waiting.for_each(|run| run.is_due = false);
        }
    }
    for run in runs.iter().filter(|run| run.is_due) {
        runs::wake(call, &run.id).await;
    }
    let sql = r#"SELECT "seq" FROM "events" WHERE "threadId" = $1 ORDER BY "seq" DESC LIMIT 1"#;
    if let Some(row) = call.db.first(sql, &[&reader.thread]).await? {
        let signals = &call.services.signals;
        signals.thread_changed(reader.thread, row.try_get(0)?);
    }
    let runs = runs.into_iter().map(|run| (run.id, run.task)).collect();
    Ok(Some(Sent { seq, runs }))
}
