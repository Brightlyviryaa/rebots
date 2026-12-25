//! A computer as the people who use its bot see it. Mirrors
//! `apps/api/src/computers/computer-status.ts` and what `packages/adapters/src/computers/computer-disk.ts`
//! reads of a stored computer.

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::json_text;
use rakazo_core::sealed::digest;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::Computer;
use crate::models::catalog::stored_computer;
use crate::roster::ACTIVE;
use crate::rpc::Services;
use crate::rpc::error::Error;
use crate::stored::{MISMATCH, StoredShape};
use crate::threads::blocks::present;

const INVENTORY: StoredShape<'static> = StoredShape {
    table: "computers",
    name: "homeInventory",
    shape: "computer/inventory",
};
const SAVE_LIMIT: StoredShape<'static> = StoredShape {
    table: "computers",
    name: "homeSaveLimit",
    shape: "computer/save-limit",
};
/// How full the disk is before people see a warning.
const DISK_WARNING: i64 = 90;

/// What a bot is doing with its computer.
#[derive(Default)]
pub struct Work {
    pub busy: bool,
    /// Whom a run asked to take over.
    pub takeover: Option<String>,
}

/// The person whom one of the computer's runs of this bot asked to take over. A member's chat never
/// works on a shared computer, even once its bot is shared again.
async fn takeover(
    db: &impl Queries,
    computer: &Computer,
    bot: &str,
) -> Result<Option<String>, Error> {
    let member = (computer.scope == "member").then_some(&computer.user);
    if member.is_some() && computer.member_bot.as_deref() != Some(bot) {
        return Ok(None);
    }
    let shared = member.is_none().then_some(&computer.id);
    // The helpers a member's chat started work on that member's computer too.
    let sql = r#"SELECT run."userId" FROM "runs" AS run JOIN "threads" AS thread ON thread."id" = run."threadId"
        WHERE run."botId" = $1 AND run."status" = 'waiting_takeover'
            AND ($3::text IS NULL OR EXISTS (
                SELECT 1 FROM "bots" AS bot WHERE bot."id" = run."botId" AND bot."computerId" = $3))
            AND (
                coalesce(thread."memberUserId" = coalesce($2, thread."memberUserId"), false)
                OR (thread."helperBotId" IS NOT NULL AND EXISTS (
                    SELECT 1 FROM "messages" AS source JOIN "threads" AS origin ON origin."id" = source."threadId"
                    WHERE source."id" = run."sourceMessageId"
                        AND origin."memberUserId" = coalesce($2, origin."memberUserId")))
            ) = ($3::text IS NULL)
        LIMIT 1"#;
    let params: [&dyn Param; 3] = [&bot, &member, &shared];
    let row = db.first(sql, &params).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

/// Which run holds the computer for a bot, and whether one waits for a person.
pub async fn work(
    db: &impl Queries,
    computer: Option<&Computer>,
    bot: &str,
) -> Result<Work, Error> {
    let Some(computer) = computer else {
        return Ok(Work::default());
    };
    let sql = format!(
        r#"SELECT lease."expiresAt", run."status", coalesce(run."status" IN {ACTIVE}, false)
        FROM "computer_execution_leases" AS lease LEFT JOIN "runs" AS run ON run."id" = lease."runId"
        WHERE lease."computerId" = $1 AND lease."botId" = $2"#
    );
    let mut busy = false;
    if let Some(row) = db.first(&sql, &[&computer.id, &bot]).await? {
        let expires: Timestamp = row.try_get(0)?;
        let status: Option<&str> = row.try_get(1)?;
        // A run lets go of its computer a moment after it ends, and nothing signals that, so the
        // lease of one that ended is not work. A lease with no run is a boot, a reset, an update
        // or a teaching session.
        busy = match status {
            None => expires > Timestamp::now(),
            Some(status) => status != "waiting_takeover" && row.try_get(2)?,
        };
    }
    let takeover = takeover(db, computer, bot).await?;
    Ok(Work { busy, takeover })
}

/// What a column of the computer holds, or nothing when that does not match.
fn stored(
    services: &Services,
    column: &StoredShape<'_>,
    computer: &Computer,
    value: &serde_json::Value,
) -> Option<Value> {
    let value = Value::from(value.clone());
    if !value.is_truthy() {
        return None;
    }
    let read = column.read(services, &value);
    if read.is_none() {
        column.warn(services, &computer.id, MISMATCH, None);
    }
    read
}

/// Why the computer's last save was refused, while that still holds for its disk.
fn save_limit(services: &Services, computer: &Computer) -> Option<Value> {
    let last = stored(services, &SAVE_LIMIT, computer, &computer.home_save_limit)?;
    let saved = computer.home_revision_at.map(|at| at.0 as f64);
    if last.at("revision").as_str() != Some(&computer.home_revision)
        || last.at("savedAt").as_number() != saved
    {
        return None;
    }
    let same_disk = || {
        let reference = computer.provider_ref.as_deref().unwrap_or_default();
        let disk = digest(&json_text(&[computer.kind.as_str(), reference]));
        !reference.is_empty() && last.at("disk").as_str() == Some(&disk)
    };
    let generation = last.at("generation").as_number()?;
    let now = f64::from(computer.screen_generation);
    // A normal sleep revokes screen links once without replacing the disk.
    let asleep = || computer.state == "suspended" && generation + 1.0 == now && same_disk();
    (generation == now || asleep()).then_some(last)
}

fn backup_limit(services: &Services, computer: &Computer) -> Option<Value> {
    let limit = save_limit(services, computer)?;
    let unit = limit.at("limit").as_str()?;
    let maximum = limit.at(if unit == "bytes" {
        "maxBytes"
    } else {
        "maxFiles"
    });
    let selected = limit.at("selected").at(unit);
    // Caps on single files can refuse a save below the budget of the whole.
    let over = matches!((selected.as_number(), maximum.as_number()), (Some(selected), Some(maximum)) if selected > maximum);
    let saved = computer.home_revision_at.map(|at| at.iso().into());
    let shown = present([
        ("unit", unit.into()),
        (
            "maximum",
            if over {
                maximum.clone()
            } else {
                Value::Undefined
            },
        ),
        ("selected", selected.clone()),
        ("groups", limit.at("selected").at("groups").clone()),
        ("lastSavedAt", saved.unwrap_or_default()),
    ]);
    Some(shown.into())
}

/// What the last verified backup holds, when it is of the revision that is stored.
fn backup(services: &Services, computer: &Computer) -> Option<Value> {
    let revision = computer.home_storage_revision.as_deref();
    let revision = revision.filter(|revision| !revision.is_empty())?;
    let inventory = stored(services, &INVENTORY, computer, &computer.home_inventory)?;
    (inventory.at("revision").as_str() == Some(revision)).then_some(inventory)
}

/// How full the disk is, rounded up, or nothing when it was never measured.
fn disk_percent((used, free): (i64, i64)) -> Option<i64> {
    let (used, all) = (i128::from(used), i128::from(used) + i128::from(free));
    let percent = (used * 100 + all - 1).checked_div(all)?;
    i64::try_from(percent).ok()
}

/// The computer of a bot as `viewer` sees it. `shared` says whether others use it too.
pub fn shown(
    services: &Services,
    bot: (&str, &str),
    computer: Option<&Computer>,
    work: &Work,
    shared: bool,
    viewer: &str,
) -> Object {
    let (bot, bot_name) = bot;
    let kind = computer.map_or("fake", |computer| &computer.kind);
    let can = stored_computer(kind);
    let maintained = computer.is_some_and(|computer| {
        let maintenance = computer.maintenance.as_deref();
        maintenance.is_some_and(|id| !id.is_empty())
    });
    let stored = computer.map_or("stopped", |computer| &computer.state);
    let state = match stored {
        _ if can.unavailable => "stopped",
        _ if maintained => "booting",
        "quarantined" => "error",
        "suspending" => "running",
        "booting" | "running" | "suspended" | "error" => stored,
        _ => "stopped",
    };
    let by_user = computer.filter(|computer| computer.control_holder == "user");
    let own = by_user.filter(|computer| computer.held_by(viewer));
    // Only who holds the lease learns of it, which their screen hands back when it closes.
    let lease = own.filter(|computer| computer.control_bot.as_deref() == Some(bot));
    let lease = lease.and_then(|computer| computer.control_lease.as_deref());
    let restarts = computer.is_some_and(|computer| {
        !can.unavailable
            && !can.runs_on_user_machine
            && (can.force_restart || computer.provider_ref.is_none())
            && computer.state != "quarantined"
            && !maintained
    });
    let percent = computer
        .and_then(|computer| computer.disk)
        .and_then(disk_percent);
    let dismissed = computer.and_then(|computer| computer.disk_dismissed);
    let full = percent.filter(|percent| {
        *percent >= DISK_WARNING && *percent > dismissed.unwrap_or_default().into()
    });
    let text = |text: Option<&str>| Value::from(text.map(str::to_owned));
    let when = |holds: bool| if holds { true.into() } else { Value::Undefined };
    let given = |value: Option<Value>| value.unwrap_or_default();
    let is_team = computer.is_none_or(|computer| computer.scope == "team");
    // Only the person the bot asked answers it, so anyone else is offered to hand control back.
    let asked = work.takeover.as_deref() == Some(viewer);
    present([
        ("botId", bot.into()),
        (
            "computerId",
            given(computer.map(|computer| computer.id.as_str().into())),
        ),
        ("shared", when(shared)),
        (
            "controlledByOther",
            when(by_user.is_some() && own.is_none()),
        ),
        (
            "controlLeaseId",
            given(lease.filter(|lease| !lease.is_empty()).map(Value::from)),
        ),
        ("mode", if is_team { "team" } else { "dedicated" }.into()),
        ("kind", kind.into()),
        ("state", state.into()),
        (
            "controlHolder",
            computer
                .map_or("none", |computer| &computer.control_holder)
                .into(),
        ),
        (
            "controlBotId",
            text(computer.and_then(|computer| computer.control_bot.as_deref())),
        ),
        ("takeoverRequested", asked.into()),
        (
            "screenAvailable",
            (!maintained && matches!(state, "running" | "booting")).into(),
        ),
        ("screenWidth", can.screen.width.into()),
        ("screenHeight", can.screen.height.into()),
        (
            "homeRevision",
            text(computer.map(|computer| computer.home_revision.as_str())),
        ),
        ("busyBotName", text(work.busy.then_some(bot_name))),
        ("canUpdate", can.in_place_update.into()),
        (
            "repairBlocked",
            when(can.in_place_update && computer.is_some() && stored == "suspending"),
        ),
        ("forceRestartUnavailable", when(!restarts)),
        ("terminalAvailable", can.terminal.into()),
        ("runsOnUserMachine", when(can.runs_on_user_machine)),
        (
            "backup",
            given(computer.and_then(|computer| backup(services, computer))),
        ),
        (
            "backupLimit",
            given(computer.and_then(|computer| backup_limit(services, computer))),
        ),
        ("diskFullPercent", given(full.map(Value::from))),
    ])
}
