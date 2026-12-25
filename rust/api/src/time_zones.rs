//! Moves a person to another time zone, and with them the routines that follow it. Mirrors
//! `packages/adapters/src/tools/schedule/schedule-timezone.ts`.

use std::collections::BTreeSet;

use rakazo_core::failure::Failure;
use rakazo_core::routines::Planned;
use rakazo_core::zones::Zone;
use rakazo_db::error::Error as DatabaseError;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use serde_json::{Map, Value};

use crate::jobs;
use crate::rpc::Services;
use crate::rpc::error::Error;

/// Saves the zone, and what `also` saves in the same transaction. A routine in the zone its owner
/// had keeps its local times in the new one. One pinned to another zone stays, and so does one from
/// when they had none, which may be pinned on purpose. Without a zone, only the person loses theirs.
pub async fn change(
    services: &Services,
    user_id: &str,
    zone: Option<&str>,
    also: impl AsyncFnOnce(&Transaction, &[String]) -> Result<(), Error>,
) -> Result<(), Error> {
    let db = services
        .db
        .system("move the user's routines in all their spaces");
    let tx = db.begin(Options::default()).await?;
    let sql = r#"SELECT "timezone", "labs" FROM "user" WHERE "id" = $1 FOR UPDATE"#;
    let Some(row) = tx.first(sql, &[&user_id]).await? else {
        return Ok(());
    };
    let before: Option<String> = row.try_get(0)?;
    let sql = r#"UPDATE "user" SET "timezone" = $2, "updatedAt" = $3 WHERE "id" = $1"#;
    let params: [&dyn Param; 3] = [&user_id, &zone, &Timestamp::now()];
    tx.execute(sql, &params).await?;
    also(&tx, &row.try_get::<_, Vec<String>>(1)?).await?;
    let mut moved = Moved::default();
    if let (Some(before), Some(zone)) = (before.filter(|before| !before.is_empty()), zone)
        && before != zone
    {
        moved = move_routines(&tx, user_id, &before, zone).await?;
    }
    tx.commit().await?;
    for space in &moved.spaces {
        services.signals.space_changed(space, "routines");
    }
    // The change is saved by now, so a job that cannot be asked for is only logged: the worker's
    // sweep finds the routine later.
    for (routine, at) in &moved.woken {
        if let Err(error) = wake(services, routine, *at).await {
            services
                .log
                .error("timezone move wakeup enqueue", &Failure::from(error), &[]);
        }
    }
    Ok(())
}

#[derive(Default)]
struct Moved {
    spaces: BTreeSet<String>,
    /// Routines that now run at another moment.
    woken: Vec<(String, Timestamp)>,
}

async fn move_routines(
    tx: &Transaction,
    user_id: &str,
    before: &str,
    after: &str,
) -> Result<Moved, Error> {
    // Held, so that no run moves one on between the read and the write.
    let sql = r#"SELECT "id", "spaceId", "crons", "nextRunAt", "endsAt", "active", "watch" IS NOT NULL
        FROM "routines" WHERE "userId" = $1 AND "timezone" = $2 FOR UPDATE"#;
    let rows = tx.rows(sql, &[&user_id, &before]).await?;
    let (from, to) = (Zone::or_utc(before), Zone::or_utc(after));
    let now = Timestamp::now();
    let mut moved = Moved::default();
    let mut unchanged = Vec::new();
    for row in &rows {
        let id: String = row.try_get(0)?;
        let next: Option<Timestamp> = row.try_get(3)?;
        let ends: Option<Timestamp> = row.try_get(4)?;
        let planned = Planned {
            crons: row.try_get(2)?,
            next_run: next.map(|at| at.0),
            ends: ends.map(|at| at.0),
            active: row.try_get(5)?,
            watches: row.try_get(6)?,
        };
        moved.spaces.insert(row.try_get(1)?);
        let next = planned.next_run_in(&from, &to, now.0);
        let ends = planned.end_in(&from, &to);
        if next == planned.next_run && ends == planned.ends {
            unchanged.push(id);
            continue;
        }
        let next = next.map(Timestamp);
        let sql = r#"UPDATE "routines" SET "timezone" = $2, "nextRunAt" = $3, "endsAt" = $4, "updatedAt" = $5
            WHERE "id" = $1"#;
        let ends = ends.map(Timestamp);
        let params: [&dyn Param; 5] = [&id, &after, &next, &ends, &now];
        tx.execute(sql, &params).await?;
        if let Some(next) = next.filter(|_| planned.active) {
            moved.woken.push((id, next));
        }
    }
    if !unchanged.is_empty() {
        let sql = r#"UPDATE "routines" SET "timezone" = $2, "updatedAt" = $3 WHERE "id" = ANY($1)"#;
        tx.execute(sql, &[&unchanged, &after, &now]).await?;
    }
    Ok(moved)
}

/// Asks for the routine's next run, in place of the one asked for before.
async fn wake(services: &Services, routine: &str, at: Timestamp) -> Result<(), DatabaseError> {
    let payload: Map<String, Value> = [
        ("routineId".into(), routine.into()),
        ("scheduledFor".into(), at.iso().into()),
    ]
    .into_iter()
    .collect();
    let tx = services
        .db
        .system("wake a routine")
        .begin(Options::default())
        .await?;
    jobs::enqueue(
        &tx,
        "routine.wakeup",
        payload,
        &format!("routine:{routine}"),
        at,
    )
    .await?;
    tx.commit().await?;
    Ok(())
}
