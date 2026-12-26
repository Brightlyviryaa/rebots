//! Files members and bots keep. Mirrors the `artifacts` part of `apps/api/src/routes/content.ts`.

use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::engine::{GeneralPurpose, GeneralPurposeConfig};
use indexmap::IndexSet;
use rakazo_contract::value::{Object, Value};
use rakazo_core::attachments::kept_type;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::dates::instant;
use rakazo_core::js::{json_text, length, parse_json, trim};
use rakazo_core::sealed::digest;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};
use rakazo_images::markup::{Mark, Point};

use super::{given, moment, text};
use crate::artifacts::{
    self, Artifact, LISTED, Named, OWN, Stored, Upload, begin, find, invalid, keep, too_large,
    unsupported, visible,
};
use crate::bots;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::threads::target::Target;

pub const PROCEDURES: [(&str, Handler); 9] = procedures![
    "artifacts/list" => list,
    "artifacts/listSpace" => list_space,
    "artifacts/listVersions" => list_versions,
    "artifacts/create" => create,
    "artifacts/markUp" => mark_up,
    "artifacts/get" => get,
    "artifacts/getById" => get_by_id,
    "artifacts/remove" => remove,
    "artifacts/removeMany" => remove_many,
];

const PAGE: i64 = 30;
/// Reads what Node reads: a last character may carry bits that say nothing.
const BASE64: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true),
);

/// A bot's files, without those of its groups.
async fn list(call: Call, input: Value) -> Result<Value, Error> {
    let bot = bots::get(&call, given(&input, "botId")).await?;
    let sql = format!(
        r#"file."botId" = $1 AND file."groupId" IS NULL AND file."spaceId" = $2
        AND (file."memberUserId" IS NULL OR file."memberUserId" = $3) AND {LISTED}"#
    );
    let params: [&dyn Param; 3] = [&bot.id, &call.actor.space_id, &call.actor.user_id];
    let files = Artifact::all(&call.db, &sql, &params).await?;
    Ok(files.iter().map(Artifact::shown).collect::<Vec<_>>().into())
}

/// Where a list stopped and what it lists. `as_of` keeps files that came since out of it.
struct Cursor {
    created: Timestamp,
    id: String,
    bot: Option<String>,
    made: bool,
    as_of: Timestamp,
}

const CURSOR: &str = "v1.";

impl Cursor {
    fn parse(cursor: &str) -> Option<Self> {
        let cursor = URL_SAFE_NO_PAD.decode(cursor.strip_prefix(CURSOR)?).ok()?;
        let cursor: Value = parse_json(std::str::from_utf8(&cursor).ok()?).ok()?;
        let named = |name| {
            let named = cursor.at(name).as_str().filter(|id| !id.contains('\0'));
            named.map(str::to_owned)
        };
        let at = |name| cursor.at(name).as_str().and_then(instant).map(Timestamp);
        Some(Self {
            created: at("createdAt")?,
            id: named("id").filter(|id| !id.is_empty())?,
            bot: match cursor.at("botId") {
                Value::Null => None,
                _ => Some(named("botId")?),
            },
            made: match cursor.at("madeByBots") {
                Value::Undefined | Value::Null => false,
                Value::Bool(made) => *made,
                _ => return None,
            },
            as_of: at("asOf")?,
        })
    }

    fn write(&self) -> String {
        let cursor: [(&str, Value); 5] = [
            ("createdAt", self.created.iso().into()),
            ("id", self.id.as_str().into()),
            ("botId", self.bot.clone().into()),
            ("madeByBots", self.made.into()),
            ("asOf", self.as_of.iso().into()),
        ];
        let cursor = Value::from(Object::from_iter(cursor));
        let cursor = json_text(&serde_json::Value::from(cursor));
        format!("{CURSOR}{}", URL_SAFE_NO_PAD.encode(cursor))
    }
}

/// The newest version of each file, under the id its first version gave it.
async fn list_space(call: Call, input: Value) -> Result<Value, Error> {
    let bot = input.at("botId").as_str().filter(|bot| !bot.is_empty());
    if let Some(bot) = bot {
        bots::get(&call, bot).await?;
    }
    let made = input.at("madeByBots").is_truthy();
    let from = input.at("cursor").as_str().filter(|from| !from.is_empty());
    let from = from.map(|from| {
        let cursor = Cursor::parse(from);
        let same = cursor.filter(|cursor| cursor.bot.as_deref() == bot && cursor.made == made);
        same.ok_or_else(|| invalid("Invalid artifact cursor"))
    });
    let from = from.transpose()?;
    let as_of = from.as_ref().map_or_else(Timestamp::now, |from| from.as_of);
    let (last, last_id) = from
        .map(|from| (Some(from.created), Some(from.id)))
        .unwrap_or_default();
    let take = input
        .at("limit")
        .as_number()
        .map_or(PAGE, |take| take as i64);
    let visible = visible(&call, "$2").await?;
    let sql = format!(
        r#"WITH scoped AS (
            SELECT file.*, coalesce(file."rootArtifactId", file."id") AS "familyId" FROM "artifacts" AS file
            WHERE file."spaceId" = $1 AND ($3::text IS NULL OR file."botId" = $3) AND {visible}
                AND file."createdAt" <= $4 AND {LISTED}
        ), latest AS (
            SELECT DISTINCT ON ("familyId") * FROM scoped ORDER BY "familyId", "version" DESC
        ), counts AS (
            SELECT "familyId", count(*)::int AS "versionCount" FROM scoped GROUP BY "familyId"
        )
        SELECT latest."familyId", latest."botId", latest."groupId", latest."runId", latest."name",
            latest."description", latest."mimeType", latest."size", latest."version", latest."createdAt",
            counts."versionCount", latest."id"
        FROM latest JOIN counts ON counts."familyId" = latest."familyId"
        WHERE (NOT $5 OR latest."runId" IS NOT NULL OR latest."meetingSessionId" IS NOT NULL)
            AND ($6::timestamp IS NULL OR (latest."createdAt", latest."id") < ($6, $7))
        ORDER BY latest."createdAt" DESC, latest."id" DESC LIMIT $8"#
    );
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let most = take + 1;
    let params: [&dyn Param; 8] = [space, user, &bot, &as_of, &made, &last, &last_id, &most];
    let mut rows = call.db.rows(&sql, &params).await?;
    let more = rows.len() as i64 > take;
    if more {
        rows.pop();
    }
    let next = match rows.last().filter(|_| more) {
        Some(row) => Some(Cursor {
            created: row.try_get(9)?,
            id: row.try_get(11)?,
            bot: bot.map(str::to_owned),
            made,
            as_of,
        }),
        None => None,
    };
    let items = rows.iter().map(|row| {
        let item: [(&str, Value); 11] = [
            ("id", text(row, 0)?),
            ("botId", text(row, 1)?),
            ("groupId", text(row, 2)?),
            ("runId", text(row, 3)?),
            ("name", text(row, 4)?),
            ("description", text(row, 5)?),
            ("mimeType", text(row, 6)?),
            ("size", row.try_get::<_, i32>(7)?.into()),
            ("version", row.try_get::<_, i32>(8)?.into()),
            ("versionCount", row.try_get::<_, i32>(10)?.into()),
            ("createdAt", moment(row, 9)?),
        ];
        Ok(Object::from_iter(item))
    });
    let items = items.collect::<Result<Vec<_>, Error>>()?;
    let next = next.map(|next| next.write());
    let answer: [(&str, Value); 2] = [("items", items.into()), ("nextCursor", next.into())];
    Ok(Object::from_iter(answer).into())
}

async fn list_versions(call: Call, input: Value) -> Result<Value, Error> {
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let visible = visible(&call, "$3").await?;
    let within = format!(r#"file."spaceId" = $2 AND {visible}"#);
    let sql = format!(
        r#"SELECT coalesce(file."rootArtifactId", file."id") FROM "artifacts" AS file
        WHERE file."id" = $1 AND {within} AND {OWN}"#
    );
    let id = given(&input, "familyId");
    let named = call.db.first(&sql, &[&id, space, user]).await?;
    let root: String = named.ok_or(Error::Missing)?.try_get(0)?;
    let sql = format!(
        r#"(file."id" = $1 OR file."rootArtifactId" = $1) AND {within} ORDER BY file."version" DESC"#
    );
    let files = Artifact::all(&call.db, &sql, &[&root, space, user]).await?;
    Ok(files.iter().map(Artifact::shown).collect::<Vec<_>>().into())
}

/// The bytes a client sent, which are not more than the deployment takes.
fn decoded(call: &Call, content: &str) -> Result<Vec<u8>, Error> {
    let content = trim(content);
    if content.is_empty() {
        return Err(invalid("Attachment content is empty"));
    }
    let most = call.services.site.upload_bytes;
    let too_large = || invalid(too_large(most));
    if length(content) > most.div_ceil(3) * 4 {
        return Err(too_large());
    }
    let bytes = BASE64.decode(content);
    let bytes = bytes.map_err(|_| invalid("Attachment content is not valid base64"))?;
    if bytes.len() > most {
        return Err(too_large());
    }
    Ok(bytes)
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    target.assert_shown(&input)?;
    let named = |name| {
        input
            .at(name)
            .as_str()
            .filter(|given: &&str| !given.is_empty())
    };
    let upload = Upload {
        bot: target.first_bot()?,
        group: named("groupId"),
        name: given(&input, "name"),
        description: named("description"),
        nonce: named("clientNonce"),
        expected: named("expectedThreadId"),
        alone: false,
        pointed: false,
    };
    let begun = begin(&call, &upload).await?;
    if let Some(file) = begun.earlier {
        return Ok(file.shown().into());
    }
    let reported = given(&input, "mimeType");
    let kind = kept_type(upload.name, reported);
    let kind = kind.ok_or_else(|| invalid(unsupported(reported)))?;
    let stored = {
        let bytes = decoded(&call, given(&input, "contentBase64"))?;
        Stored {
            key: call
                .services
                .files
                .put(&call.actor.space_id, &bytes)
                .await?,
            kind,
            size: bytes.len(),
            hash: digest(&bytes),
        }
    };
    let kept = keep(&call, &upload, begun.member.as_deref(), stored).await?;
    Ok(kept.file.shown().into())
}

/// Keeps a copy of a picture of the chat with marks drawn on it. The original stays as it was.
async fn mark_up(call: Call, input: Value) -> Result<Value, Error> {
    let target = Target::get(&call, &input).await?;
    let bot = target.first_bot()?;
    target.assert_shown(&input)?;
    let named = |name| {
        input
            .at(name)
            .as_str()
            .filter(|given: &&str| !given.is_empty())
    };
    let upload = Upload {
        bot,
        group: named("groupId"),
        name: "",
        description: None,
        nonce: named("clientNonce"),
        expected: named("expectedThreadId"),
        alone: true,
        pointed: false,
    };
    let point = |point: &Value| -> Point {
        let place = |index| point.as_array().and_then(|point| point.get(index));
        [0, 1].map(|index| place(index).and_then(Value::as_number).unwrap_or_default())
    };
    let marks = input.at("marks").as_array().unwrap_or_default().iter();
    let marks = marks.map(|mark| match mark.at("kind").as_str() {
        Some("stroke") => {
            let points = mark.at("points").as_array().unwrap_or_default();
            Mark::Stroke(points.iter().map(point).collect())
        }
        Some("box") => Mark::Region(point(mark.at("from")), point(mark.at("to"))),
        _ => Mark::Pin(point(mark.at("at"))),
    });
    let marks = marks.collect();
    let copy = artifacts::mark_up(&call, &upload, given(&input, "artifactId"), marks).await?;
    Ok(copy.shown().into())
}

/// The file with all it holds.
async fn whole(call: &Call, file: &Artifact) -> Result<Value, Error> {
    let bytes = file.open(call).await?.all().await?;
    let mut shown = file.shown();
    shown.insert("contentBase64", BASE64.encode(bytes));
    Ok(shown.into())
}

async fn get(call: Call, input: Value) -> Result<Value, Error> {
    // Refuses a bot or group the member does not reach.
    Target::get(&call, &input).await?;
    let named = |name| {
        input
            .at(name)
            .as_str()
            .filter(|given: &&str| !given.is_empty())
    };
    let named = match (named("groupId"), named("botId")) {
        (Some(group), _) => Named::Group(group),
        (None, Some(bot)) => Named::Bot(bot),
        (None, None) => return Err(Error::Missing),
    };
    let file = find(&call, given(&input, "artifactId"), named).await?;
    whole(&call, &file).await
}

async fn get_by_id(call: Call, input: Value) -> Result<Value, Error> {
    let file = find(&call, given(&input, "artifactId"), Named::Neither).await?;
    whole(&call, &file).await
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    artifacts::remove(&call, given(&input, "artifactId")).await?;
    Ok(super::ok())
}

/// Deletes what the member may delete and names what they may only read. A file they do not see
/// is not told from one that is gone.
async fn remove_many(call: Call, input: Value) -> Result<Value, Error> {
    let ids = input.at("artifactIds").as_array().unwrap_or_default();
    let ids: IndexSet<&str> = ids.iter().filter_map(Value::as_str).collect();
    let mut read_only = Vec::new();
    for id in ids {
        match artifacts::remove(&call, id).await {
            Ok(()) | Err(Error::Missing) => {}
            Err(Error::Client(ClientError {
                kind: Kind::Forbidden,
                ..
            })) => read_only.push(Value::from(id)),
            Err(error) => {
                // Files before this one may be gone already.
                let signals = &call.services.signals;
                signals.space_changed(&call.actor.space_id, "artifacts");
                return Err(error);
            }
        }
    }
    Ok(Object::from_iter([("readOnlyIds", Value::from(read_only))]).into())
}
