//! Things picked on screen, which only go to a member's own chat with a bot. Mirrors
//! `apps/api/src/threads/point-chat.ts`.

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use crate::artifacts::Upload;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Refuses an upload to any other chat than the member's own with its bot.
pub async fn assert_upload(
    db: &impl Queries,
    call: &Call,
    upload: &Upload<'_>,
) -> Result<(), Error> {
    let sql = r#"SELECT 1 FROM "threads" AS thread
        JOIN "space_members" AS member
            ON member."spaceId" = thread."spaceId" AND member."userId" = thread."memberUserId"
        WHERE thread."id" = $1 AND thread."spaceId" = $2 AND thread."memberBotId" = $3
            AND thread."memberUserId" = $4"#;
    let expected = upload.expected.filter(|_| upload.group.is_none());
    if let Some(thread) = expected {
        let (space, user) = (&call.actor.space_id, &call.actor.user_id);
        let params: [&dyn Param; 4] = [&thread, space, &upload.bot, user];
        if db.first(sql, &params).await?.is_some() {
            return Ok(());
        }
    }
    let message = "Things picked on screen can only be sent to your own chat with a bot.";
    Err(ClientError::new(Kind::BadRequest, message).into())
}
