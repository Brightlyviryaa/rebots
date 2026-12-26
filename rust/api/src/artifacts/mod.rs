//! The files members and bots keep. Mirrors `apps/api/src/content/artifacts.ts` and
//! `packages/db/src/artifacts/artifact-versions.ts`.

mod create;
mod markup;
mod remove;

use rakazo_contract::value::{Object, Value};
use rakazo_core::attachments::is_screenshot;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::parse_json;
use rakazo_db::Row;
use rakazo_db::content::RowRef;
use rakazo_db::content::models::MEETING_SESSION;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

pub use self::create::{Stored, Upload, begin, invalid, keep, too_large, unsupported};
pub use self::markup::{Markups, mark_up};
pub use self::remove::remove;
use crate::bots;
use crate::routes::space_owner;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::storage::Reading;
use crate::stored::StoredShape;

/// Pictures a reply kept for the bot's own later turns, which people are never given.
macro_rules! screenshots {
    () => {
        "'image/jpeg;profile=step-screenshot', 'image/png;profile=step-screenshot',
        'image/webp;profile=step-screenshot', 'image/gif;profile=step-screenshot'"
    };
}
pub const SCREENSHOTS: &str = screenshots!();
/// What people manage.
pub const OWN: &str = concat!(r#"file."mimeType" NOT IN ("#, screenshots!(), ")");
/// What lists show. The page of an app in a chat is a file only for its card there.
pub const LISTED: &str = concat!(
    r#"file."mimeType" NOT IN ('text/html;profile=mcp-app', "#,
    screenshots!(),
    ")"
);

const COLUMNS: &str = r#"file."id", file."botId", file."groupId", file."runId", file."name",
    file."description", file."mimeType", file."size", file."version", file."createdAt",
    file."memberUserId", file."storageKey", file."hash""#;

pub struct Artifact {
    pub id: String,
    pub bot: Option<String>,
    group: Option<String>,
    run: Option<String>,
    name: String,
    description: Option<String>,
    pub kind: String,
    pub size: i32,
    version: i32,
    created: Timestamp,
    /// The member whose private chat it is from.
    member: Option<String>,
    key: String,
    pub hash: String,
}

impl Artifact {
    fn read(row: &Row) -> Result<Self, Error> {
        Ok(Self {
            id: row.try_get(0)?,
            bot: row.try_get(1)?,
            group: row.try_get(2)?,
            run: row.try_get(3)?,
            name: row.try_get(4)?,
            description: row.try_get(5)?,
            kind: row.try_get(6)?,
            size: row.try_get(7)?,
            version: row.try_get(8)?,
            created: row.try_get(9)?,
            member: row.try_get(10)?,
            key: row.try_get(11)?,
            hash: row.try_get(12)?,
        })
    }

    /// The files of `file` that `rest` picks.
    pub async fn all(
        db: &impl Queries,
        rest: &str,
        params: &[&dyn Param],
    ) -> Result<Vec<Self>, Error> {
        let sql = format!(r#"SELECT {COLUMNS} FROM "artifacts" AS file WHERE {rest}"#);
        let rows = db.rows(&sql, params).await?;
        rows.iter().map(Self::read).collect()
    }

    pub fn shown(&self) -> Object {
        let shown: [(&str, Value); 10] = [
            ("id", self.id.as_str().into()),
            ("botId", self.bot.clone().into()),
            ("groupId", self.group.clone().into()),
            ("runId", self.run.clone().into()),
            ("name", self.name.as_str().into()),
            ("description", self.description.clone().into()),
            ("mimeType", self.kind.as_str().into()),
            ("size", self.size.into()),
            ("version", self.version.into()),
            ("createdAt", self.created.iso().into()),
        ];
        shown.into_iter().collect()
    }

    /// Opens what the file holds.
    pub async fn open(&self, call: &Call) -> Result<Reading, Error> {
        if let Some(meeting) = self.key.strip_prefix(TRANSCRIPT) {
            return transcript(call, meeting).await.map(Reading::of);
        }
        if self.key.starts_with(ELSEWHERE) {
            return Err(elsewhere().into());
        }
        let files = &call.services.files;
        Ok(files.open(&call.actor.space_id, &self.key).await?)
    }
}

/// Files in the deployment's object storage, which only the TypeScript API reaches.
const ELSEWHERE: &str = "object:";
/// A view of what was said in a meeting, which is stored with the meeting.
const TRANSCRIPT: &str = "meeting-transcript:";

fn elsewhere() -> Failure {
    Failure::new("This artifact requires the configured object storage")
}

/// Deletes what a file holds. A transcript goes with its meeting.
pub async fn discard(call: &Call, key: &str) -> Result<(), Failure> {
    if key.starts_with(TRANSCRIPT) {
        return Ok(());
    }
    if key.starts_with(ELSEWHERE) {
        return Err(elsewhere());
    }
    let files = &call.services.files;
    files.remove(&call.actor.space_id, key).await
}

/// What was said in a meeting whose transcript is shared, a line a turn.
async fn transcript(call: &Call, meeting: &str) -> Result<String, Error> {
    let sql = r#"SELECT "transcript", "userId" FROM "meeting_sessions" AS meeting
        WHERE "id" = $1 AND "spaceId" = $2 AND "shareTranscript" AND "status" = 'ready'
            AND EXISTS (SELECT 1 FROM "artifacts" AS file WHERE file."meetingSessionId" = meeting."id")"#;
    let space = &call.actor.space_id;
    let row = call.db.first(sql, &[&meeting, space]).await?;
    let stored = row.map(|row| Ok::<_, Error>((row.try_get(0)?, row.try_get::<_, String>(1)?)));
    let Some((Some(sealed), owner)) = stored.transpose()? else {
        return Err(Failure::new("Meeting transcript is unavailable").into());
    };
    let at = RowRef {
        id: meeting,
        owner: &owner,
        space_id: Some(space),
    };
    let vault = call.services.db.vault();
    let text = vault.open_text(&MEETING_SESSION, &at, "transcript", sealed);
    let turns = parse_json(&text.await?).ok();
    let shape = StoredShape {
        table: "meeting_sessions",
        name: "transcript",
        shape: "meeting/turns",
    };
    let turns = turns.and_then(|turns: Value| shape.read(&call.services, &turns));
    let Some(turns) = turns else {
        shape.report(
            &call.services,
            meeting,
            "Stored meeting transcript is invalid",
        );
        let message = "This transcript couldn’t be read.";
        return Err(ClientError::new(Kind::ServiceUnavailable, message).into());
    };
    let turns = turns.as_array().unwrap_or_default();
    let lines = turns.iter().map(|turn| {
        let part = |name| turn.at(name).as_str().unwrap_or_default();
        let seconds = (turn.at("startMs").as_number().unwrap_or_default() / 1000.0).floor();
        let (minutes, seconds) = ((seconds / 60.0).floor(), seconds % 60.0);
        format!(
            "[{minutes}:{seconds:02}] {}: {}",
            part("speaker"),
            part("text")
        )
    });
    Ok(lines.collect::<Vec<_>>().join("\n"))
}

/// Which rows of `file` the member may see: none from someone else's private chat, and none of a
/// bot hidden from them unless they own the Space. The parameter holds their id.
pub async fn visible(call: &Call, user: &str) -> Result<String, Error> {
    let own = format!(r#"(file."memberUserId" IS NULL OR file."memberUserId" = {user})"#);
    if space_owner(call).await? {
        return Ok(own);
    }
    let bot = bots::visible("bot", user);
    Ok(format!(
        r#"{own} AND (file."botId" IS NULL OR EXISTS (SELECT 1 FROM "bots" AS bot
            WHERE bot."id" = file."botId" AND bot."spaceId" = file."spaceId" AND {bot}))"#
    ))
}

/// The bot or group whose file is asked for, when the caller names one.
#[derive(Clone, Copy)]
pub enum Named<'a> {
    Bot(&'a str),
    Group(&'a str),
    Neither,
}

/// A file the member's client may read. Only a group's are reached through the group.
pub async fn find(call: &Call, id: &str, named: Named<'_>) -> Result<Artifact, Error> {
    let (within, target) = match named {
        Named::Bot(bot) => (r#"file."botId" = $4 AND file."groupId" IS NULL"#, Some(bot)),
        Named::Group(group) => (r#"file."groupId" = $4"#, Some(group)),
        Named::Neither => ("$4::text IS NULL", None),
    };
    let visible = visible(call, "$3").await?;
    let sql = format!(r#"file."id" = $1 AND file."spaceId" = $2 AND {visible} AND {within}"#);
    let params: [&dyn Param; 4] = [&id, &call.actor.space_id, &call.actor.user_id, &target];
    let found = Artifact::all(&call.db, &sql, &params).await?.pop();
    let found = found.filter(|file| !is_screenshot(&file.kind));
    found.ok_or(Error::Missing)
}
