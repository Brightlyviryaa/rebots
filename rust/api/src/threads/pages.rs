//! A chat's messages, page by page. Mirrors `loadMessagePage` in
//! `apps/api/src/threads/thread-message-pages.ts`.

use std::collections::VecDeque;

use rakazo_contract::value::Value;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::blocks::{has_shared_files, is_peer_receipt, marks_unread, present};
use super::messages::{COLUMNS, Message, Reader, shown, visible};
use crate::rpc::error::Error;

pub const SIZE: usize = 100;

/// Which messages are asked for.
#[derive(Default)]
pub struct Asked {
    /// Older than this place.
    pub before: Option<f64>,
    /// Whether what bots do for each other is asked for too.
    pub peer_runs: bool,
    /// Whether a page of nothing but receipts is one.
    pub receipts: bool,
}

pub struct Page {
    pub messages: Vec<Value>,
    /// Where the messages before these end, when there are any.
    pub older: Option<i32>,
}

/// The newest messages of the chat, or those before a place in it.
pub async fn load(
    db: &impl Queries,
    reader: &Reader<'_>,
    asked: Asked,
    size: usize,
) -> Result<Page, Error> {
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "messages" AS m WHERE m."threadId" = $1 AND ($2::float8 IS NULL OR m."seq" < $2)
        ORDER BY m."seq" DESC LIMIT $3"#
    );
    let mut before = asked.before;
    let mut carried: VecDeque<Message> = VecDeque::new();
    loop {
        let remaining = size - carried.len();
        let limit = size as i64 + 1;
        let params: [&dyn Param; 3] = [&reader.thread, &before, &limit];
        let mut page = Message::all(db, reader, &sql, &params).await?;
        let older = page.len() > size;
        page.truncate(size);
        page.reverse();
        let oldest = page.first().map(|message| message.seq);
        let mut seen = match asked.peer_runs {
            true => page,
            false => visible(db, page).await?,
        };
        let is_ordinary = |message: &Message| !is_peer_receipt(&message.blocks.all);
        let ordinary = seen.iter().rposition(is_ordinary);
        let keep = asked.receipts || asked.peer_runs || !older || ordinary.is_some();
        // Saved updates and deliveries of files are carried across pages of nothing but receipts,
        // whatever the reader has read, which can change while the chat opens.
        if !keep {
            seen.retain(|message| {
                let blocks = &message.blocks.all;
                marks_unread(blocks) || has_shared_files(blocks)
            });
        }
        let start = seen.len().saturating_sub(remaining);
        // The latest ordinary reply and every receipt after it stay in view, so the page can grow
        // by as many messages as were carried.
        let start = ordinary.map_or(start, |ordinary| start.min(ordinary));
        let kept = seen.split_off(start);
        if keep || kept.len() == remaining {
            let consumed = match start {
                0 => oldest,
                _ => kept.first().map(|message| message.seq),
            };
            let cursor = consumed.filter(|_| older || start > 0);
            let messages = kept.into_iter().chain(carried).collect();
            return Ok(Page {
                messages: shown(db, reader, messages).await?,
                older: cursor,
            });
        }
        for message in kept.into_iter().rev() {
            carried.push_front(message);
        }
        before = oldest.map(f64::from);
    }
}

/// The messages around a message or a place, or nothing when the message is not in the chat.
pub async fn around(
    db: &impl Queries,
    reader: &Reader<'_>,
    around: &Value,
    peer_runs: bool,
) -> Result<Option<Value>, Error> {
    let mut place = around.at("seq").as_number();
    if let Some(id) = around.at("messageId").as_str()
        && place.is_none()
    {
        let sql = r#"SELECT "seq" FROM "messages" WHERE "id" = $1 AND "threadId" = $2"#;
        let row = db.first(sql, &[&id, &reader.thread]).await?;
        let row = row.map(|row| row.try_get::<_, i32>(0)).transpose()?;
        place = row.map(f64::from);
    }
    let Some(place) = place else {
        return Ok(None);
    };
    let half = (SIZE / 2) as f64;
    let (first, last) = ((place - half).max(0.0), place + half);
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "messages" AS m WHERE m."threadId" = $1 AND m."seq" >= $2 AND m."seq" <= $3
        ORDER BY m."seq" LIMIT $4"#
    );
    let params: [&dyn Param; 4] = [&reader.thread, &first, &last, &(SIZE as i64)];
    let page = Message::all(db, reader, &sql, &params).await?;
    let covered = page.last().filter(|_| page.len() >= SIZE);
    let covered = covered.map_or(last, |message| message.seq.into());
    let oldest = page.first().map(|message| message.seq);
    let mut cursor = None;
    if let Some(oldest) = oldest {
        let sql = r#"SELECT 1 FROM "messages" WHERE "threadId" = $1 AND "seq" < $2 LIMIT 1"#;
        let older = db.first(sql, &[&reader.thread, &oldest]).await?;
        cursor = older.map(|_| oldest);
    }
    let page = match peer_runs {
        true => page,
        false => visible(db, page).await?,
    };
    let page = present([
        ("threadId", reader.thread.into()),
        ("messages", shown(db, reader, page).await?.into()),
        ("olderCursor", cursor.into()),
        ("coveredThroughSeq", covered.into()),
    ]);
    Ok(Some(page.into()))
}
