//! The small row a change of a routine leaves in its chat. Mirrors
//! `packages/adapters/src/routines/routine-notice.ts` and `routine-thread.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::prefix;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::Routine;
use crate::bots;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::{Event, Note, append, locking, note};

const NAME_LENGTH: usize = 200;

/// Says in the routine's chat what happened to it: its name, never its prompt or its schedule. The
/// change is saved by then, so one that cannot be said is only logged.
pub async fn say(call: &Call, routine: &Routine, change: &str) {
    let say = async {
        try_to_say(call, routine, change)
            .await
            .map_err(Error::into_failure)
    };
    call.services.log.best_effort("routine notice", say).await;
}

async fn try_to_say(call: &Call, routine: &Routine, change: &str) -> Result<(), Error> {
    let thread = match &routine.thread_id {
        Some(thread) => Some(thread.clone()),
        None => home(call, routine).await?,
    };
    let Some(thread) = thread else {
        return Ok(());
    };
    let mut block: Object = [
        ("kind", "routine_event"),
        ("change", change),
        ("name", prefix(&routine.name, NAME_LENGTH)),
    ]
    .into_iter()
    .collect();
    // Its creator can read the key back from the row, which never holds it.
    if routine.webhook
        && routine.active
        && !matches!(change, "deleted" | "disabled")
        && has_key(call, &routine.bot_id).await?
    {
        block.insert("webhook", true);
    }
    let blocks = Value::from(vec![Value::from(block)]);
    let db = &call.services.db;
    let tx = call.db.begin(locking()).await?;
    let row = Note {
        thread_id: &thread,
        bot_id: Some(&routine.bot_id),
        role: "system",
        unread: false,
        blocks: blocks.clone(),
    };
    let id = note(db, &tx, row).await?;
    let payload = [
        ("messageId", Value::from(id)),
        ("role", "system".into()),
        ("blocks", blocks),
    ];
    let event = Event {
        space_id: &routine.space_id,
        thread_id: &thread,
        bot_id: &routine.bot_id,
        run_id: None,
        kind: "thread.message.created",
        payload: payload.into_iter().collect(),
    };
    let seq = append(db, &tx, event).await?;
    tx.commit().await?;
    call.services.signals.thread_changed(&thread, seq);
    Ok(())
}

/// Whether the bot has a key that starts its routines.
async fn has_key(call: &Call, bot_id: &str) -> Result<bool, Error> {
    let sql = r#"SELECT coalesce("webhookSecretId", '') <> '' FROM "bots" WHERE "id" = $1"#;
    let row = call.db.first(sql, &[&bot_id]).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?.unwrap_or(false))
}

/// The chat of a routine that was made in none of its own. A private bot has one with each member,
/// and a shared one has none for a routine from a private chat, so that a member's work never lands
/// where others read.
async fn home(call: &Call, routine: &Routine) -> Result<Option<String>, Error> {
    let sql = r#"SELECT "conversationMode" = 'private', (SELECT "id" FROM "threads" WHERE "botId" = $1)
        FROM "bots" WHERE "id" = $1 AND "spaceId" = $2"#;
    let params: [&dyn Param; 2] = [&routine.bot_id, &routine.space_id];
    let Some(bot) = call.db.first(sql, &params).await? else {
        return Ok(None);
    };
    if bot.try_get(0)? {
        let own = routine.member_user_id.as_ref();
        let user = own.unwrap_or(&routine.user_id);
        let thread = bots::thread_of(&call.db, &routine.space_id, user, &routine.bot_id);
        return Ok(Some(thread.await?));
    }
    let thread: Option<String> = bot.try_get(1)?;
    Ok(thread.filter(|_| routine.member_user_id.is_none()))
}
