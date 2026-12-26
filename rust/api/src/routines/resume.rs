//! Turns routines back on that went off when their bots were archived. Mirrors
//! `resumeRoutinesAfterRestore` in `apps/api/src/routines/routine-resume.ts`.

use rakazo_core::routines::{Runs, is_one_shot};
use rakazo_core::zones::Zone;
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::Timestamp;

use super::wake_in;
use crate::bots::changeable;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// How long after it is turned on a routine first looks at what it watches.
const FIRST_LOOK_MS: i64 = 2_000;
/// The member's own ones that are still marked, of bots that are still back. A routine works with
/// its owner's accounts, so other members turn theirs on themselves.
const MARKED: &str = r#"routine."botId" = ANY($1) AND routine."userId" = $2 AND routine."resumeOnRestore"
    AND EXISTS (SELECT 1 FROM "bots" AS bot WHERE bot."id" = routine."botId" AND bot."archivedAt" IS NULL)"#;

/// Each goes on with its next time from now. One that was to run once stays off, as the time it was
/// set for is gone. `asks` has it checked that the member may change the bot.
pub async fn resume(call: &Call, bots: &[String], asks: bool) -> Result<(), Error> {
    let user = &call.actor.user_id;
    let sql = format!(
        r#"SELECT routine."id", routine."spaceId" FROM "routines" AS routine WHERE {MARKED}"#
    );
    let mut spaces: Vec<String> = Vec::new();
    for row in call.db.rows(&sql, &[&bots, user]).await? {
        resume_one(call, bots, row.try_get(0)?, asks).await?;
        let space: String = row.try_get(1)?;
        if !spaces.contains(&space) {
            spaces.push(space);
        }
    }
    for space in &spaces {
        call.services.signals.space_changed(space, "routines");
    }
    Ok(())
}

async fn resume_one(call: &Call, bots: &[String], id: &str, asks: bool) -> Result<(), Error> {
    let tx = call.db.begin(Options::default()).await?;
    // Held first, so that its time comes from the schedule it has now.
    let lock = r#"SELECT "id" FROM "routines" WHERE "id" = $1 FOR UPDATE"#;
    tx.execute(lock, &[&id]).await?;
    let sql = format!(
        r#"SELECT routine."botId", routine."active", routine."crons", routine."timezone",
            COALESCE(routine."watch" <> 'null'::jsonb, false)
        FROM "routines" AS routine WHERE {MARKED} AND routine."id" = $3"#
    );
    let row = tx.first(&sql, &[&bots, &call.actor.user_id, &id]).await?;
    let Some(row) = row else {
        return Ok(());
    };
    if asks {
        changeable(&tx, &call.actor, row.try_get(0)?).await?;
    }
    let (active, crons): (bool, Vec<String>) = (row.try_get(1)?, row.try_get(2)?);
    let now = Timestamp::now();
    if active || is_one_shot(&crons) {
        let sql =
            r#"UPDATE "routines" SET "resumeOnRestore" = false, "updatedAt" = $2 WHERE "id" = $1"#;
        tx.execute(sql, &[&id, &now]).await?;
        return Ok(tx.commit().await?);
    }
    let next = match row.try_get(4)? {
        true => Some(Timestamp(now.0 + FIRST_LOOK_MS)),
        false => next(&crons, row.try_get(3)?, now),
    };
    let sql = r#"UPDATE "routines" SET "active" = true, "nextRunAt" = $2, "resumeOnRestore" = false, "updatedAt" = $3
        WHERE "id" = $1"#;
    tx.execute(sql, &[&id, &next, &now]).await?;
    if let Some(next) = next {
        wake_in(&tx, id, next).await?;
    }
    Ok(tx.commit().await?)
}

/// The next time of the schedules that repeat. One that cannot be read has none.
fn next(crons: &[String], zone: &str, now: Timestamp) -> Option<Timestamp> {
    let zone = Zone::or_utc(zone);
    let repeats = crons
        .iter()
        .filter(|cron| !is_one_shot(std::slice::from_ref(cron)));
    let times = repeats.filter_map(|cron| Runs::new(cron, &zone).ok()?.after(now.0));
    times.min().map(Timestamp)
}
