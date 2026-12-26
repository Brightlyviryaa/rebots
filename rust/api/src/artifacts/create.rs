//! Keeping a file, as the next version of the one with its name.

use rakazo_core::attachments::stored_name;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::value::{Name, Param, Timestamp};
use rakazo_db::{row_id, text};

use super::{Artifact, COLUMNS, LISTED, discard};
use crate::bots::chat_moved;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::assert_works;
use crate::threads::point;

/// Tries at a version that another upload of the same name also took.
const ATTEMPTS: usize = 5;

/// A file as the member names it and the chat it is for.
#[derive(Clone, Copy)]
pub struct Upload<'a> {
    /// The bot, or the group's first one.
    pub bot: &'a str,
    pub group: Option<&'a str>,
    pub name: &'a str,
    pub description: Option<&'a str>,
    /// Names this upload, so a retry finds the file the first try kept.
    pub nonce: Option<&'a str>,
    /// The chat the client shows.
    pub expected: Option<&'a str>,
    /// Whether it is a file of its own, not the next version of the one with its name.
    pub alone: bool,
    /// Whether it shows something picked on screen. Such a file is alone.
    pub pointed: bool,
}

/// What an upload wrote.
pub struct Stored {
    pub key: String,
    pub kind: &'static str,
    pub size: usize,
    pub hash: String,
}

pub struct Uploaded {
    pub file: Artifact,
    /// Whether an earlier try had kept it.
    pub replayed: bool,
}

/// What the member can correct about a file.
pub fn invalid(message: impl Into<String>) -> Error {
    ClientError::new(Kind::BadRequest, message).into()
}

/// What is said of a file people may not add.
pub fn unsupported(reported: &str) -> String {
    format!("Unsupported attachment type: {reported}")
}

/// What is said of a file larger than the deployment takes.
pub fn too_large(most: usize) -> String {
    format!("Attachment exceeds the {} MiB limit", most / (1024 * 1024))
}

/// The member whose own chat with a private bot the file is for.
async fn audience(
    db: &impl Queries,
    call: &Call,
    upload: &Upload<'_>,
    lock: &str,
) -> Result<Option<String>, Error> {
    if upload.group.is_some() {
        return Ok(None);
    }
    let sql = format!(
        r#"SELECT "conversationMode" = 'private' FROM "bots" WHERE "id" = $1 AND "spaceId" = $2{lock}"#
    );
    let params: [&dyn Param; 2] = [&upload.bot, &call.actor.space_id];
    let row = db.first(&sql, &params).await?;
    let private = row.map_or(Ok(false), |row| row.try_get(0))?;
    Ok(private.then(|| call.actor.user_id.clone()))
}

async fn earlier(
    db: &impl Queries,
    call: &Call,
    upload: &Upload<'_>,
) -> Result<Option<Artifact>, Error> {
    let Some(nonce) = upload.nonce else {
        return Ok(None);
    };
    let own = r#"file."spaceId" = $1 AND file."userId" = $2 AND file."clientNonce" = $3"#;
    let params: [&dyn Param; 3] = [&call.actor.space_id, &call.actor.user_id, &nonce];
    let Some(file) = Artifact::all(db, own, &params).await?.pop() else {
        return Ok(None);
    };
    // A group's first bot can change between tries, so only the group counts there.
    let same = match upload.group {
        Some(group) => file.group.as_deref() == Some(group),
        None => file.group.is_none() && file.bot.as_deref() == Some(upload.bot),
    };
    if same {
        Ok(Some(file))
    } else {
        Err(Error::Missing)
    }
}

/// What an upload finds before anything of it is written.
pub struct Begun {
    /// The member whose own chat the file is for. It has to be the same once the file is written.
    pub member: Option<String>,
    /// The file an earlier try kept.
    pub earlier: Option<Artifact>,
}

/// Refuses a repeated upload when its chat is not the one the first try was for.
pub async fn begin(call: &Call, upload: &Upload<'_>) -> Result<Begun, Error> {
    let earlier = earlier(&call.db, call, upload).await?;
    let member = audience(&call.db, call, upload, "").await?;
    let moved = |file: &Artifact| upload.group.is_none() && file.member != member;
    if earlier.as_ref().is_some_and(moved) {
        return Err(chat_moved());
    }
    Ok(Begun { member, earlier })
}

/// Keeps what was written as a file of this chat, or deletes it when that fails.
pub async fn keep(
    call: &Call,
    upload: &Upload<'_>,
    member: Option<&str>,
    stored: Stored,
) -> Result<Uploaded, Error> {
    // Once the commit begins, a lost answer can hide a row that is there.
    let mut committing = false;
    let kept = record(call, upload, member, &stored, &mut committing).await;
    let unused = match &kept {
        Ok(uploaded) => uploaded.replayed,
        Err(_) => !committing,
    };
    if unused {
        let _ = discard(call, &stored.key).await;
    }
    kept
}

async fn record(
    call: &Call,
    upload: &Upload<'_>,
    member: Option<&str>,
    stored: &Stored,
    committing: &mut bool,
) -> Result<Uploaded, Error> {
    let name = stored_name(upload.name, stored.kind);
    let mut tries = 1;
    loop {
        let tx = call.db.begin(Options::default()).await?;
        let made = attempt(&tx, call, upload, member, stored, &name).await;
        match made {
            Ok(uploaded) => {
                *committing = !uploaded.replayed;
                tx.commit().await?;
                return Ok(uploaded);
            }
            Err(Error::Database(error)) if tries < ATTEMPTS && error.is_unique_violation() => {
                tries += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

async fn attempt(
    tx: &Transaction,
    call: &Call,
    upload: &Upload<'_>,
    member: Option<&str>,
    stored: &Stored,
    name: &str,
) -> Result<Uploaded, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    // The row and the lock go by the name as it is stored.
    let known = text::stored_name(name);
    let mut family = vec![space, upload.bot, upload.group.unwrap_or_default()];
    family.extend(member);
    family.push("");
    // Uploads of one name wait for each other, folded as the lookup folds it.
    let lock =
        "SELECT pg_advisory_xact_lock(hashtextextended($1::text || lower($2::text), 0))::text";
    tx.first(lock, &[&family.join("\u{1f}"), &&*known]).await?;
    let latest = format!(
        r#"SELECT coalesce(file."rootArtifactId", file."id"), file."version" + 1 FROM "artifacts" AS file
        WHERE file."spaceId" = $1 AND file."botId" = $2 AND file."groupId" IS NOT DISTINCT FROM $3
            AND file."memberUserId" IS NOT DISTINCT FROM $4 AND lower(file."name") = lower($5)
            AND NOT file."standalone" AND {LISTED}
        ORDER BY file."version" DESC, file."createdAt" DESC LIMIT 1"#
    );
    let params: [&dyn Param; 5] = [space, &upload.bot, &upload.group, &member, &&*known];
    let latest = tx.first(&latest, &params).await?;
    let (mut root, mut version): (Option<String>, i32) = match latest {
        Some(row) => (row.try_get(0)?, row.try_get(1)?),
        None => (None, 1),
    };
    if upload.pointed {
        assert_works(tx, space).await?;
        point::assert_upload(tx, call, upload).await?;
    }
    if upload.alone {
        (root, version) = (None, 1);
    }
    // A bot that switches between shared and private chats waits for this upload.
    let own = audience(tx, call, upload, " FOR SHARE").await?;
    if own.as_deref() != member {
        return Err(chat_moved());
    }
    if let Some(expected) = upload.expected.filter(|_| !upload.pointed) {
        let shown =
            r#"SELECT 1 FROM "threads" WHERE "id" = $1 AND "memberUserId" IS NOT DISTINCT FROM $2"#;
        let shown = tx.first(shown, &[&expected, &member]).await?;
        shown.ok_or_else(chat_moved)?;
    }
    // Another try of the same upload waited on the same lock.
    if let Some(file) = earlier(tx, call, upload).await? {
        if upload.group.is_none() && file.member.as_deref() != member {
            return Err(chat_moved());
        }
        return Ok(Uploaded {
            file,
            replayed: true,
        });
    }
    let size = i32::try_from(stored.size);
    let size = size.map_err(|_| Failure::new("The file is too large to keep"))?;
    let description = upload.description.map(trim);
    let description = description.filter(|description| !description.is_empty());
    let sql = format!(
        r#"INSERT INTO "artifacts" AS file ("id", "spaceId", "userId", "botId", "groupId", "memberUserId", "name",
            "description", "mimeType", "size", "hash", "storageKey", "rootArtifactId", "version", "standalone",
            "clientNonce", "createdAt")
        VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)
        RETURNING {COLUMNS}"#
    );
    let params: [&dyn Param; 17] = [
        &row_id::create()?,
        space,
        user,
        &upload.bot,
        &upload.group,
        &member,
        &Name(name),
        &description,
        &stored.kind,
        &size,
        &stored.hash,
        &stored.key,
        &root,
        &version,
        &upload.alone,
        &upload.nonce,
        &Timestamp::now(),
    ];
    let row = tx.first(&sql, &params).await?.ok_or(Error::Missing)?;
    Ok(Uploaded {
        file: Artifact::read(&row)?,
        replayed: false,
    })
}
