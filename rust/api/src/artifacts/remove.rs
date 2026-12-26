//! Deleting a file with all its versions.

use rakazo_db::query::{Options, Queries};
use rakazo_db::value::Param;

use super::{Artifact, OWN, discard, visible};
use crate::bots::assert_changeable;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Deletes every version the member may see. What a version holds goes before its row, and the
/// first version goes last, so a deletion that stops halfway can be repeated.
pub async fn remove(call: &Call, id: &str) -> Result<(), Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let visible = visible(call, "$3").await?;
    let within = format!(r#"file."spaceId" = $2 AND {visible}"#);
    let named = format!(
        r#"SELECT coalesce(file."rootArtifactId", file."id"), file."botId", file."memberUserId" IS NULL
        FROM "artifacts" AS file WHERE file."id" = $1 AND {within} AND {OWN}"#
    );
    let named = call.db.first(&named, &[&id, space, user]).await?;
    let named = named.ok_or(Error::Missing)?;
    let (root, bot, shared): (String, Option<String>, bool) =
        (named.try_get(0)?, named.try_get(1)?, named.try_get(2)?);
    if let Some(bot) = bot.filter(|_| shared) {
        assert_changeable(&call.db, &call.actor, &bot).await?;
    }
    // What the member may see is looked at anew for each one. The first version comes last.
    let next = format!(
        r#"(file."id" = $1 OR file."rootArtifactId" = $1) AND {within}
        ORDER BY file."id" = $1 LIMIT 1"#
    );
    let params: [&dyn Param; 3] = [&root, space, user];
    while let Some(file) = Artifact::all(&call.db, &next, &params).await?.pop() {
        if file.id != root {
            discard(call, &file.key).await?;
            let sql = r#"DELETE FROM "artifacts" WHERE "id" = $1"#;
            call.db.execute(sql, &[&file.id]).await?;
        } else if remove_first(call, &file).await? {
            break;
        }
    }
    Ok(())
}

/// Deletes the first version unless another came meanwhile. False when one did.
async fn remove_first(call: &Call, file: &Artifact) -> Result<bool, Error> {
    let tx = call.db.begin(Options::default()).await?;
    let sql = r#"SELECT 1 FROM "artifacts" WHERE "id" = $1 FOR UPDATE"#;
    if tx.first(sql, &[&file.id]).await?.is_none() {
        return Ok(true);
    }
    let sql = r#"SELECT 1 FROM "artifacts" WHERE "rootArtifactId" = $1 LIMIT 1"#;
    if tx.first(sql, &[&file.id]).await?.is_some() {
        return Ok(false);
    }
    discard(call, &file.key).await?;
    let sql = r#"DELETE FROM "artifacts" WHERE "id" = $1"#;
    tx.execute(sql, &[&file.id]).await?;
    tx.commit().await?;
    Ok(true)
}
