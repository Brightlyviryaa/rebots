//! Pictures in messages. Mirrors `apps/api/src/threads/thread-images.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};

use super::blocks::{checked, is_true, kind, present};
use super::messages::{Reader, author};
use super::target::Target;
use super::write::Row;
use super::{Event, append, hold, locking};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Keeps a picture of the member's own message from the models that read the chat.
pub async fn skip(
    call: &Call,
    target: &Target,
    message: &str,
    artifact: &str,
) -> Result<(), Error> {
    let reader = Reader::of(call, &target.thread);
    let tx = call.db.begin(locking()).await?;
    hold(&tx, reader.thread).await?;
    let own = r#"m."id" = $2 AND m."role" = 'user' AND m."authorUserId" = $3"#;
    let found = Row::all(&tx, &reader, own, &[&message, &reader.viewer]).await?;
    let missing = || ClientError::new(Kind::NotFound, "Image attachment not found.");
    let row = found.into_iter().next().ok_or_else(missing)?;
    let is_it = |block: &Value| {
        kind(block) == Some("image") && block.at("artifactId").as_str() == Some(artifact)
    };
    let blocks = row.blocks(&reader);
    let picture = blocks.all.iter().find(|block| is_it(block));
    let picture = picture.map(std::slice::from_ref);
    let is_whole = picture.is_some_and(|picture| checked(reader.services, picture).is_some());
    if !blocks.intact || !is_whole {
        return Err(missing().into());
    }
    let (id, seq) = (row.id.clone(), row.seq);
    let changed = row.change(&tx, &reader, |_, block| {
        let shown = is_it(block) && !is_true(block.at("skipModel"));
        let mut block = block.as_object().filter(|_| shown)?.clone();
        block.insert("skipModel", true);
        Some(block.into())
    });
    let Some(blocks) = changed.await? else {
        return Ok(());
    };
    let payload = present([
        ("messageId", id.into()),
        ("seq", seq.into()),
        ("role", "user".into()),
        ("author", author(&tx, &reader).await?),
        ("blocks", blocks.into()),
    ]);
    let event = Event {
        space_id: reader.space,
        thread_id: reader.thread,
        bot_id: target.first_bot()?,
        run_id: None,
        kind: "thread.message.updated",
        payload,
    };
    let seq = append(&call.services.db, &tx, event).await?;
    tx.commit().await?;
    call.services.signals.thread_changed(reader.thread, seq);
    Ok(())
}
