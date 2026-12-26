//! What waits for a person across their Spaces. Mirrors
//! `packages/db/src/threads/unread-inbox-chats.ts`.

use std::collections::HashSet;

use rakazo_db::Database;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use crate::auth::session::Actor;
use crate::organizations::GUEST;
use crate::rpc::error::Error;
use crate::spaces::home_organization;
use crate::spaces::navigation::organizations;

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

/// How many chats the inbox lists as unread for a person who is in this Space, in every Space that
/// shows around it.
pub async fn unread(db: &Database, user_id: &str, space_id: &str) -> Result<i64, Error> {
    let db = db.system("count unread inbox chats across the member's Spaces");
    let actor = Actor {
        user_id: user_id.to_owned(),
        space_id: space_id.to_owned(),
    };
    let home = home_organization(&db, &actor).await?;
    let around = match organizations(&db, user_id, &home).await? {
        Some(inbox) => inbox.into_keys().collect(),
        None => vec![home],
    };
    let sql = format!(
        r#"SELECT count(*) FROM "space_members" AS placed
        JOIN "member" AS own ON own."organizationId" = placed."organizationId" AND own."userId" = placed."userId"
        JOIN "threads" AS thread ON thread."spaceId" = placed."spaceId"
        JOIN "thread_reads" AS state ON state."threadId" = thread."id" AND state."userId" = placed."userId"
        WHERE placed."userId" = $1 AND (placed."organizationId" = ANY($3) OR own."role" = $4) AND {UNREAD}"#
    );
    let params: [&dyn Param; 4] = [&user_id, &GROUP_MIN, &around, &GUEST];
    let row = db.first(&sql, &params).await?;
    Ok(row.map_or(Ok(0), |row| row.try_get(0))?)
}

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
