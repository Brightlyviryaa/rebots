//! Puts bots away and brings them back. Mirrors `archiveBot` in
//! `packages/adapters/src/bots/child-bots.ts` and `apps/api/src/routines/routine-resume.ts`.

use rakazo_db::query::{Options, Queries, Transaction, retry_conflicts};
use rakazo_db::value::Timestamp;

use super::access::release_calendars;
use super::{Control, assert_manageable, changeable, get_any};
use crate::computers::assign::assert_room;
use crate::routines::{self, resume};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::stop::{Which, end};

/// Ends all that the bot does and takes it out of everyone's lists. Once more finishes what an
/// earlier attempt left.
pub async fn archive(call: &Call, bot_id: &str) -> Result<(), Error> {
    let bot = get_any(call, bot_id).await?.id;
    let control = Control::read(&call.db, &call.actor, &bot).await?;
    // First, so that nothing stops for who may not. It is asked again once the bot is held.
    assert_manageable(&call.db, &call.actor, &bot, &control).await?;
    let now = Timestamp::now();
    let tx = call.db.begin(Options::default()).await?;
    let bots = [bot.clone()];
    let work = Which {
        bots: Some(&bots),
        ..Which::default()
    };
    end(call, &tx, work, now).await?;
    let paused = pause_routines(&tx, &bot).await?;
    let sql = r#"UPDATE "computer_execution_leases" SET "expiresAt" = $2, "updatedAt" = $3 WHERE "botId" = $1"#;
    tx.execute(sql, &[&bot, &Timestamp(0), &now]).await?;
    leave_computers(&tx, &bot, now).await?;
    let control = Control::locked(&tx, &call.actor, &bot).await?;
    assert_manageable(&tx, &call.actor, &bot, &control).await?;
    let sql = r#"UPDATE "bots" SET "archivedAt" = COALESCE("archivedAt", $2), "pinned" = false, "updatedAt" = $2 WHERE "id" = $1"#;
    tx.execute(sql, &[&bot, &now]).await?;
    release_calendars(&tx, &bot, &[]).await?;
    tx.commit().await?;
    let signals = &call.services.signals;
    for kind in ["runs", "routines"] {
        signals.space_changed(&call.actor.space_id, kind);
    }
    for routine in &paused {
        // One that comes up finds its routine off.
        let _ = routines::forget(&call.services, routine).await;
    }
    Ok(())
}

/// Turns the bot's routines off, and marks those that were on for when it comes back. A member's
/// private ones stop with it too, though whoever archives the bot does not see them.
async fn pause_routines(tx: &Transaction, bot: &str) -> Result<Vec<String>, Error> {
    let everyone = tx.elevate("bot archive routines").await?;
    let sql = r#"UPDATE "routines" SET "resumeOnRestore" = true WHERE "botId" = $1 AND "active" RETURNING "id""#;
    let mut paused = Vec::new();
    for row in everyone.rows(sql, &[&bot]).await? {
        paused.push(row.try_get(0)?);
    }
    let sql = r#"UPDATE "routines" SET "active" = false, "nextRunAt" = NULL, "updatedAt" = $2 WHERE "botId" = $1"#;
    everyone.execute(sql, &[&bot, &Timestamp::now()]).await?;
    everyone.restore().await?;
    Ok(paused)
}

/// Whether one of the computers the bot works on is on: its own, that of a member for it, or the
/// Space's, on which it has a screen.
const IS_ON: &str = r#"SELECT 1 FROM "computers" AS computer JOIN "bots" AS bot ON bot."id" = $1
    WHERE computer."providerRef" <> '' AND (computer."state" = 'running' AND (computer."scopeKey" = 'bot:' || bot."id"
            OR computer."scope" = 'member' AND computer."memberBotId" = bot."id")
        OR computer."id" = bot."computerId" AND computer."scope" = 'team'
            AND computer."state" NOT IN ('stopped', 'suspended')) LIMIT 1"#;

/// Gives up the bot's computers and takes its screen from who holds it. A computer that is on, and
/// a lesson that is shown on the screen, are the TypeScript API's to end.
async fn leave_computers(tx: &Transaction, bot: &str, now: Timestamp) -> Result<(), Error> {
    if tx.first(IS_ON, &[&bot]).await?.is_some() {
        return Err(Error::Elsewhere);
    }
    let sql = r#"SELECT "controlLeaseId" FROM "computers" WHERE "controlBotId" = $1 AND "controlLeaseId" IS NOT NULL"#;
    let mut held: Vec<String> = Vec::new();
    for row in tx.rows(sql, &[&bot]).await? {
        held.push(row.try_get(0)?);
    }
    if !held.is_empty() {
        let everyone = tx.elevate("find the lessons of an ended lease").await?;
        let sql = r#"SELECT 1 FROM "taught_skills" WHERE "status" = 'recording' AND "recording"->>'controlLeaseId' = ANY($1) LIMIT 1"#;
        let lesson = everyone.first(sql, &[&held]).await?;
        everyone.restore().await?;
        if lesson.is_some() {
            return Err(Error::Elsewhere);
        }
    }
    let sql = r#"UPDATE "computers" SET "controlHolder" = 'none', "controlLeaseId" = NULL, "controlUserId" = NULL,
            "controlLeaseExpiresAt" = NULL, "controlBotId" = NULL, "updatedAt" = $2
        WHERE "controlBotId" = $1"#;
    tx.execute(sql, &[&bot, &now]).await?;
    let sql = r#"UPDATE "computers" SET "state" = 'stopped', "runningSince" = NULL, "awakeUntil" = NULL,
            "lastForegroundAt" = NULL, "updatedAt" = $2
        WHERE "scopeKey" = 'bot:' || $1::text AND "state" NOT IN ('running', 'quarantined')"#;
    tx.execute(sql, &[&bot, &now]).await?;
    Ok(())
}

/// Takes the bot out of the archive, with the member's own routines that stopped with it. Once more
/// finishes what an earlier attempt left.
pub async fn restore(call: &Call, bot_id: &str) -> Result<(), Error> {
    let bot = get_any(call, bot_id).await?.id;
    let control = Control::read(&call.db, &call.actor, &bot).await?;
    assert_manageable(&call.db, &call.actor, &bot, &control).await?;
    let sql = r#"SELECT 1 FROM "bots" WHERE "id" = $1 AND "archivedAt" IS NOT NULL"#;
    if call.db.first(sql, &[&bot]).await?.is_some() {
        retry_conflicts(async || {
            let tx = call.db.begin(Options::default()).await?;
            bring_back(call, &tx, &bot).await?;
            changeable(&tx, &call.actor, &bot).await?;
            Ok::<_, Error>(tx.commit().await?)
        })
        .await?;
    }
    resume::resume(call, &[bot], true).await
}

/// Takes the bot out of the archive, unless its computer is one more than that one's owner may have
/// in use.
pub async fn bring_back(call: &Call, tx: &Transaction, bot: &str) -> Result<(), Error> {
    let sql = r#"SELECT computer."userId", computer."scopeKey" FROM "bots" AS bot
        JOIN "computers" AS computer ON computer."id" = bot."computerId" WHERE bot."id" = $1"#;
    if let Some(most) = call.services.site.computers.most
        && let Some(row) = tx.first(sql, &[&bot]).await?
    {
        assert_room(tx, row.try_get(0)?, row.try_get(1)?, most).await?;
    }
    let sql = r#"UPDATE "bots" SET "archivedAt" = NULL, "updatedAt" = $2 WHERE "id" = $1"#;
    tx.execute(sql, &[&bot, &Timestamp::now()]).await?;
    Ok(())
}
