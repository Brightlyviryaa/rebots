//! How far each member has read a chat, and whether they snoozed or muted it. Someone without a
//! row has read it all. Mirrors `packages/db/src/threads/thread-reads.ts` and `read-advance.ts`.

use rakazo_contract::value::Value;
use rakazo_db::query::{Queries, Scoped, Transaction, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};

use super::blocks::present;
use super::locking;
use super::messages::{Reader, any_visible_after};
use crate::bots::thread_of;
use crate::organizations::lock;
use crate::rpc::error::{Error, Refused};

const SNOOZE_MAX_MS: i64 = 366 * 24 * 60 * 60 * 1000;

/// Holds the chat, so that no message lands and nobody clears it, and answers its newest place.
async fn latest(tx: &Transaction, reader: &Reader<'_>) -> Result<Option<i32>, Error> {
    let sql = r#"SELECT "nextMessageSeq" - 1 FROM "threads" WHERE "id" = $1 AND "spaceId" = $2 FOR SHARE"#;
    let row = tx.first(sql, &[&reader.thread, &reader.space]).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

/// Where a reader is after they saw the chat up to a place.
struct Advance {
    seq: i32,
    all: bool,
    /// Where the divider goes that marks what was new.
    divider: Option<i32>,
    changes: bool,
}

impl Advance {
    fn of(latest: i32, unread: bool, woke: bool, read: i32, displayed: Option<i32>) -> Self {
        // The clients' word is a limit: they may show a cached chat that is behind this one.
        let cap = displayed.map_or(latest, |displayed| displayed.min(latest));
        let current = !unread && !woke && read >= latest;
        let seq = read.max(cap);
        // Marked as unread by hand, a chat is read past its newest message. So the clients' word
        // decides, not how far it was read.
        let all = !current && cap >= latest;
        Self {
            seq,
            all,
            divider: Some(read).filter(|read| !current && unread && *read < latest),
            changes: !current && (seq != read || all || woke),
        }
    }
}

/// Marks the chat read, up to what the client shows when it says so. Answers where the reader was.
pub async fn read(
    db: &Scoped,
    reader: &Reader<'_>,
    displayed: Option<f64>,
) -> Result<(Option<i32>, Value), Error> {
    retry_conflicts(|| async {
        let tx = db.begin(locking()).await?;
        let Some(latest) = latest(&tx, reader).await? else {
            let nothing = present([("ok", true.into()), ("unreadAfterSeq", Value::Null)]);
            return Ok((None, nothing.into()));
        };
        let sql = r#"SELECT "unread", "lastReadSeq", COALESCE("snoozedUntil" <= now(), false) FROM "thread_reads"
            WHERE "threadId" = $1 AND "userId" = $2 FOR UPDATE"#;
        let row = tx.first(sql, &[&reader.thread, &reader.viewer]).await?;
        let Some(row) = row else {
            return Ok((None, answer(None, false)));
        };
        let (unread, at, woke): (bool, i32, bool) =
            (row.try_get(0)?, row.try_get(1)?, row.try_get(2)?);
        // Past the newest message there is nothing to show, however far that is.
        #[allow(clippy::cast_possible_truncation)]
        let mut displayed = displayed.map(|seq| seq.min(f64::from(latest)) as i32);
        // A chat does not show a bot's own steps, so no client can say it showed them.
        if let Some(seq) = displayed.filter(|seq| unread && *seq < latest)
            && !any_visible_after(&tx, reader, seq).await?
        {
            displayed = Some(latest);
        }
        let advance = Advance::of(latest, unread, woke, at, displayed);
        if advance.changes {
            let sql = r#"UPDATE "thread_reads" SET "lastReadSeq" = $3, "unread" = "unread" AND NOT $4,
                "snoozedUntil" = CASE WHEN $5 THEN NULL ELSE "snoozedUntil" END
                WHERE "threadId" = $1 AND "userId" = $2"#;
            let params: [&dyn Param; 5] = [
                &reader.thread,
                &reader.viewer,
                &advance.seq,
                &advance.all,
                &woke,
            ];
            tx.execute(sql, &params).await?;
        }
        tx.commit().await?;
        let answer = answer(advance.divider, unread && !advance.all);
        Ok((advance.divider, answer))
    })
    .await
}

fn answer(divider: Option<i32>, unread: bool) -> Value {
    let answer = present([
        ("ok", true.into()),
        ("unreadAfterSeq", divider.into()),
        ("unread", unread.into()),
    ]);
    answer.into()
}

const UNREAD: &str = r#"INSERT INTO "thread_reads" ("threadId", "userId", "spaceId", "unread", "lastReadSeq")
    VALUES ($1, $2, $3, true, $4) ON CONFLICT ("threadId", "userId") DO UPDATE SET "unread" = true"#;

/// Marks the chat unread. The divider stays where it was.
pub async fn unread(db: &Scoped, reader: &Reader<'_>) -> Result<(), Error> {
    write(db, reader, UNREAD, None).await
}

/// Marks the chat unread from one of its messages on.
pub async fn unread_from(db: &Scoped, reader: &Reader<'_>, message: &str) -> Result<(), Error> {
    let gone = || Refused::new("NOT_FOUND", 404, "Not Found");
    retry_conflicts(|| async {
        let tx = db.begin(locking()).await?;
        latest(&tx, reader).await?.ok_or_else(gone)?;
        let sql = r#"SELECT "seq" - 1 FROM "messages" WHERE "id" = $1 AND "threadId" = $2"#;
        let row = tx.first(sql, &[&message, &reader.thread]).await?;
        let before: i32 = row.ok_or_else(gone)?.try_get(0)?;
        let sql = format!(r#"{UNREAD}, "lastReadSeq" = EXCLUDED."lastReadSeq""#);
        let params: [&dyn Param; 4] = [&reader.thread, &reader.viewer, &reader.space, &before];
        tx.execute(&sql, &params).await?;
        Ok::<_, Error>(tx.commit().await?)
    })
    .await
}

/// Changes the reader's row, which is made when they have none, of a chat that is still there.
/// `value` is the statement's fifth parameter.
async fn write(
    db: &Scoped,
    reader: &Reader<'_>,
    sql: &str,
    value: Option<Timestamp>,
) -> Result<(), Error> {
    retry_conflicts(|| async {
        let tx = db.begin(locking()).await?;
        if let Some(latest) = latest(&tx, reader).await? {
            let row: [&dyn Param; 4] = [&reader.thread, &reader.viewer, &reader.space, &latest];
            match &value {
                Some(value) => {
                    let [thread, viewer, space, latest] = row;
                    tx.execute(sql, &[thread, viewer, space, latest, value])
                        .await?;
                }
                None => {
                    tx.execute(sql, &row).await?;
                }
            }
        }
        Ok::<_, Error>(tx.commit().await?)
    })
    .await
}

/// Hides the chat from the reader's list until then, or shows it again.
pub async fn snooze(db: &Scoped, reader: &Reader<'_>, until: &Value) -> Result<(), Error> {
    let Some(until) = until.as_str() else {
        let sql = r#"UPDATE "thread_reads" SET "snoozedUntil" = NULL WHERE "threadId" = $1 AND "userId" = $2"#;
        db.execute(sql, &[&reader.thread, &reader.viewer]).await?;
        return Ok(());
    };
    let now = Timestamp::now().0;
    let until = rakazo_core::dates::instant(until);
    let until = until.filter(|until| *until > now && *until - now <= SNOOZE_MAX_MS);
    let until = until
        .ok_or_else(|| Refused::new("BAD_REQUEST", 400, "Pick a time within the next year"))?;
    let sql = r#"INSERT INTO "thread_reads" ("threadId", "userId", "spaceId", "lastReadSeq", "snoozedUntil")
        VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT ("threadId", "userId") DO UPDATE SET "snoozedUntil" = EXCLUDED."snoozedUntil""#;
    write(db, reader, sql, Some(Timestamp(until))).await
}

/// Records whether the reader muted the chat. Saying what is so already records nothing: a chat
/// that is silent on its own then stays as silent as it was.
async fn record(tx: &Transaction, reader: &Reader<'_>, muted: bool) -> Result<bool, Error> {
    if latest(tx, reader).await?.is_none() {
        return Ok(false);
    }
    let sql = r#"SELECT COALESCE(
            (SELECT "muted" FROM "thread_reads" WHERE "threadId" = thread."id" AND "userId" = $2),
            thread."groupId" IS NULL AND COALESCE(NOT bot."notifyOnFinish", false)
        ) FROM "threads" AS thread
        LEFT JOIN "bots" AS bot ON bot."id" = COALESCE(thread."memberBotId", thread."botId")
        WHERE thread."id" = $1"#;
    let row = tx.first(sql, &[&reader.thread, &reader.viewer]).await?;
    let now: Option<bool> = row.map(|row| row.try_get(0)).transpose()?;
    if now.is_none_or(|now| now == muted) {
        return Ok(true);
    }
    put_mute(tx, reader, muted).await?;
    Ok(true)
}

/// Keeps the reader's choice, whatever it was. The caller holds the chat.
pub async fn put_mute(tx: &Transaction, reader: &Reader<'_>, muted: bool) -> Result<(), Error> {
    let sql = r#"INSERT INTO "thread_reads" ("threadId", "userId", "spaceId", "lastReadSeq", "muted")
        SELECT "id", $2, $3, "nextMessageSeq" - 1, $4 FROM "threads" WHERE "id" = $1
        ON CONFLICT ("threadId", "userId") DO UPDATE SET "muted" = EXCLUDED."muted""#;
    let params: [&dyn Param; 4] = [&reader.thread, &reader.viewer, &reader.space, &muted];
    tx.execute(sql, &params).await?;
    Ok(())
}

/// Mutes a group for the reader alone, or lets it be heard again.
pub async fn mute(db: &Scoped, reader: &Reader<'_>, muted: bool) -> Result<(), Error> {
    retry_conflicts(|| async {
        let tx = db.begin(locking()).await?;
        if latest(&tx, reader).await?.is_some() {
            // One choice at a time: there may be no row yet to hold.
            let Reader { thread, viewer, .. } = reader;
            lock(&tx, &format!("thread-read:{thread}:{viewer}")).await?;
            record(&tx, reader, muted).await?;
        }
        Ok::<_, Error>(tx.commit().await?)
    })
    .await
}

/// The same for a bot's own chat. That is looked up again under the lock a switch between one
/// shared chat and private chats takes, so that the choice does not land on a chat it replaced.
pub async fn mute_bot(
    db: &Scoped,
    reader: &Reader<'_>,
    bot: &str,
    muted: bool,
) -> Result<(), Error> {
    let tx = db.begin(locking()).await?;
    lock(&tx, &format!("bot-settings:{bot}")).await?;
    let sql = r#"SELECT bot."conversationMode" = 'private', shared."id" FROM "bots" AS bot
        LEFT JOIN "threads" AS shared ON shared."botId" = bot."id" WHERE bot."id" = $1"#;
    let row = tx.first(sql, &[&bot]).await?.ok_or(Error::Missing)?;
    let thread = match row.try_get(0)? {
        true => Some(thread_of(&tx, reader.space, reader.viewer, bot).await?),
        false => row.try_get(1)?,
    };
    let thread = thread.ok_or(Error::Missing)?;
    let own = Reader {
        thread: &thread,
        ..*reader
    };
    if !record(&tx, &own, muted).await? {
        return Err(Error::Missing);
    }
    Ok(tx.commit().await?)
}
