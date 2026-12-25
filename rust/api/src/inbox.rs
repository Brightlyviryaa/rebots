//! What waits for a person across their Spaces. Mirrors
//! `packages/db/src/threads/unread-inbox-chats.ts`.

use std::collections::HashSet;

use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use crate::rpc::error::Error;

/// A group needs this many bots that are not archived to be listed.
pub const GROUP_MIN: i64 = 2;

/// Holds for a thread, with its reader's state and Space membership, that the inbox lists as
/// unread. A snoozed chat leaves the inbox until it wakes. `$2` is `GROUP_MIN`.
const UNREAD: &str = r#"state."unread" AND (state."snoozedUntil" IS NULL OR state."snoozedUntil" <= now())
    AND thread."externalConversationId" IS NULL AND (
        EXISTS (SELECT 1 FROM "bots" AS bot WHERE bot."id" = coalesce(thread."botId", thread."memberBotId")
            AND bot."spaceId" = thread."spaceId" AND bot."archivedAt" IS NULL
            -- A private bot lists each member's own chat in place of the shared one.
            AND CASE WHEN thread."botId" IS NOT NULL THEN bot."conversationMode" = 'shared'
                ELSE bot."conversationMode" = 'private' AND thread."memberUserId" = state."userId" END
            AND (bot."access" = 'space' OR bot."userId" = state."userId" OR placed."role" LIKE '%owner%'
                OR EXISTS (SELECT 1 FROM "bot_members" AS member WHERE member."botId" = bot."id"
                    AND member."spaceId" = bot."spaceId" AND member."userId" = state."userId")))
        OR EXISTS (SELECT 1 FROM "chat_groups" AS chat WHERE chat."id" = thread."groupId"
            AND chat."spaceId" = thread."spaceId" AND chat."archivedAt" IS NULL
            AND (SELECT count(*) FROM "chat_group_members" AS member JOIN "bots" AS bot ON bot."id" = member."botId"
                WHERE member."groupId" = chat."id" AND bot."archivedAt" IS NULL) >= $2))"#;

/// The organizations with an unread chat in a Space the person belongs to.
pub async fn unread_organizations(
    db: &impl Queries,
    user_id: &str,
) -> Result<HashSet<String>, Error> {
    let sql = format!(
        r#"SELECT DISTINCT placed."organizationId" FROM "space_members" AS placed
        JOIN "spaces" AS space ON space."id" = placed."spaceId" AND space."deletingAt" IS NULL
        JOIN "thread_reads" AS state ON state."spaceId" = placed."spaceId" AND state."userId" = placed."userId"
        JOIN "threads" AS thread ON thread."id" = state."threadId"
        WHERE placed."userId" = $1 AND {UNREAD}"#
    );
    let params: [&dyn Param; 2] = [&user_id, &GROUP_MIN];
    let rows = db.rows(&sql, &params).await?;
    let found = rows.iter().map(|row| Ok(row.try_get(0)?));
    found.collect()
}
