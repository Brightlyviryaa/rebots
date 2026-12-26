//! A bot's picture as a file, so that lists of bots stay small and a client keeps what it has.
//! Mirrors `apps/api/src/bots/bot-avatar-file.ts`.

use base64::Engine;
use http::header::{
    CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH, VARY, WWW_AUTHENTICATE,
    X_CONTENT_TYPE_OPTIONS,
};
use http::{HeaderMap, HeaderName, HeaderValue, Response, StatusCode};
use rakazo_core::body::{Body, empty, full};
use rakazo_core::failure::Failure;
use rakazo_core::headers::joined;
use rakazo_core::js::{BASE64, decode_component};
use rakazo_core::sealed::digest;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;
use rakazo_images::avatars::drawing::Appearance;
use rakazo_images::avatars::picture;

use super::conditional::names;
use crate::bots::visible;
use crate::push::Sender;
use crate::rpc::Services;
use crate::rpc::error::Error;
use crate::spaces::is_owner;

const PATH: &str = "/api/v1/bot-avatars/";
pub const ROUTE: &str = "/api/v1/bot-avatars/:spaceId/:botId/:version";
/// In place of the version: any bot's picture, drawn ones too, small and for a watch's black page.
const SMALL: &str = "small";

fn version(color: &str) -> String {
    let mut version = digest(color);
    version.truncate(32);
    version
}

/// The address a photo is read from, which changes with the photo.
pub fn file(space: &str, bot: &str, color: &str) -> Option<String> {
    let safe = |id: &str| {
        let safe = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
        !id.is_empty() && id.bytes().all(safe)
    };
    let is_named = picture(color).is_some() && safe(space) && safe(bot);
    is_named.then(|| format!("{PATH}{space}/{bot}/{}", version(color)))
}

pub struct Asked {
    space: String,
    bot: String,
    version: String,
}

impl Asked {
    pub fn of(path: &str) -> Option<Self> {
        let mut parts = path.strip_prefix(PATH)?.split('/').map(|part| {
            let part = decode_component(part).unwrap_or(part.into()).into_owned();
            Some(part).filter(|part| !part.is_empty())
        });
        let asked = Self {
            space: parts.next()??,
            bot: parts.next()??,
            version: parts.next()??,
        };
        parts.next().is_none().then_some(asked)
    }

    /// The bot, for somebody who may see it now, archived or not.
    async fn bot(&self, services: &Services, user: &str) -> Result<Option<Sender>, Error> {
        if [&self.space, &self.bot].iter().any(|id| id.contains('\0')) {
            return Ok(None);
        }
        let db = services.db.tenant(&self.space, user);
        let owner = is_owner(&db, &self.space, user).await?;
        let sql = format!(
            r#"SELECT bot."id", bot."name", bot."color", bot."avatarSet" FROM "bots" AS bot
            JOIN "spaces" AS space ON space."id" = bot."spaceId" AND space."pausedAt" IS NULL
            JOIN "space_members" AS placed ON placed."spaceId" = space."id" AND placed."userId" = $3
            WHERE bot."id" = $1 AND bot."spaceId" = $2 AND ($4 OR {})"#,
            visible("bot", "$3")
        );
        let params: [&dyn Param; 4] = [&self.bot, &self.space, &user, &owner];
        let row = db.first(&sql, &params).await?;
        let sender = row.map(|row| {
            Ok::<_, Error>(Sender {
                id: row.try_get(0)?,
                name: row.try_get(1)?,
                color: row.try_get(2)?,
                set: Some(row.try_get(3)?),
            })
        });
        sender.transpose()
    }
}

fn bare(status: StatusCode) -> Response<Body> {
    let mut response = Response::new(empty());
    *response.status_mut() = status;
    let never = HeaderValue::from_static("no-store");
    response.headers_mut().insert(CACHE_CONTROL, never);
    response
}

/// What a client may keep, if it asks each time whether it still may see it.
fn kept(status: StatusCode, body: Vec<u8>) -> Response<Body> {
    let mut response = Response::new(full(body));
    *response.status_mut() = status;
    let headers = [
        (CACHE_CONTROL, "private, no-cache"),
        (
            HeaderName::from_static("cross-origin-resource-policy"),
            "same-origin",
        ),
        (VARY, "Cookie, Authorization"),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    for (name, value) in headers {
        response
            .headers_mut()
            .insert(name, HeaderValue::from_static(value));
    }
    response
}

pub async fn answer(
    services: &Services,
    user: Option<&str>,
    asked: &Asked,
    headers: &HeaderMap,
) -> Result<Response<Body>, Error> {
    let Some(user) = user else {
        let mut response = bare(StatusCode::UNAUTHORIZED);
        let how = HeaderValue::from_static("Bearer realm=\"rakazo\"");
        response.headers_mut().insert(WWW_AUTHENTICATE, how);
        return Ok(response);
    };
    let missing = || Ok(bare(StatusCode::NOT_FOUND));
    let Some(bot) = asked.bot(services, user).await? else {
        return missing();
    };
    let decoded = |base64: &str| {
        let bytes = BASE64.decode(base64);
        bytes.map_err(|error| Error::from(Failure::of(&error)))
    };
    let photo = picture(&bot.color);
    if asked.version == SMALL {
        let drawn = services.portraits.of(&services.log, &bot, Appearance::Dark);
        let drawn = drawn.await;
        let Some(small) = drawn.as_ref().and_then(|drawn| drawn.small.as_deref()) else {
            return missing();
        };
        let kind = HeaderValue::from_static(match photo {
            Some(_) => "image/jpeg",
            None => "image/png",
        });
        let mut response = kept(StatusCode::OK, decoded(small)?);
        response.headers_mut().insert(CONTENT_TYPE, kind);
        return Ok(response);
    }
    let Some((kind, base64)) = photo.filter(|_| asked.version == version(&bot.color)) else {
        return missing();
    };
    let has_it = joined(headers, IF_NONE_MATCH).is_some_and(|list| names(&list, &asked.version));
    let value = |text: &str| {
        let value = HeaderValue::from_str(text);
        value.map_err(|error| Error::from(Failure::of(&error)))
    };
    let mut response = match has_it {
        true => kept(StatusCode::NOT_MODIFIED, Vec::new()),
        false => kept(StatusCode::OK, decoded(base64)?),
    };
    let headers = response.headers_mut();
    if !has_it {
        headers.insert(CONTENT_TYPE, value(kind)?);
    }
    headers.insert(ETAG, value(&format!("\"{}\"", asked.version))?);
    Ok(response)
}
