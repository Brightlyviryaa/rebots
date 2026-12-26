//! A file as the plain body of a request or an answer, so a large one goes to and from the disk as
//! it arrives. Mirrors `apps/api/src/content/artifact-routes.ts`.

use std::sync::atomic::Ordering;

use futures_util::stream::{StreamExt, iter, try_unfold};
use http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE,
    ETAG, IF_NONE_MATCH, VARY, X_CONTENT_TYPE_OPTIONS,
};
use http::{HeaderMap, HeaderValue, Request, Response, StatusCode, Uri};
use http_body_util::BodyExt;
use hyper::body::{Bytes, Incoming};
use rakazo_contract::value::{Object, Value};
use rakazo_core::answer::{BODY_LIMIT, json, refuse};
use rakazo_core::attachments::kept_type;
use rakazo_core::body::{Body, BoxError, Deadline, empty, streamed};
use rakazo_core::failure::Failure;
use rakazo_core::headers::joined;
use rakazo_core::js::{decode_component, length, trim};
use rakazo_core::logging::inherit;
use sha2::{Digest, Sha256};
use url::form_urlencoded;

use super::conditional::names;
use crate::artifacts::{
    Artifact, Named, Stored, Upload, begin, find, keep, too_large, unsupported,
};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::storage::Reading;
use crate::threads::point;
use crate::threads::target::Target;

const NAME_MAX: usize = 255;
const NONCE_MAX: usize = 200;
/// What proxies log for a client that went away.
const CLIENT_LEFT: StatusCode = match StatusCode::from_u16(499) {
    Ok(status) => status,
    Err(_) => StatusCode::BAD_REQUEST,
};
const FILE_NAME: &str = "x-rakazo-file-name";

/// What the address asks for. The first of two parts with one name counts.
struct Query(Vec<(String, String)>);

impl Query {
    fn of(address: &Uri) -> Self {
        let query = address.query().unwrap_or_default().as_bytes();
        Self(form_urlencoded::parse(query).into_owned().collect())
    }

    fn get(&self, name: &str) -> Option<&str> {
        let part = self.0.iter().find(|(own, _)| own == name);
        part.map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    }

    /// The bot or group it names, if any. Nothing for both, or for what the database refuses.
    fn target(&self) -> Option<Named<'_>> {
        if self.0.iter().any(|(_, value)| value.contains('\0')) {
            return None;
        }
        match (self.get("botId"), self.get("groupId")) {
            (Some(_), Some(_)) => None,
            (Some(bot), None) => Some(Named::Bot(bot)),
            (None, Some(group)) => Some(Named::Group(group)),
            (None, None) => Some(Named::Neither),
        }
    }
}

/// The chat of the bot or group named, which the member has to reach, and which has to be the one
/// their client shows.
async fn chat(call: &Call, named: Named<'_>, expected: Option<&str>) -> Result<Target, Error> {
    let (name, id) = match named {
        Named::Bot(id) => ("botId", id),
        Named::Group(id) => ("groupId", id),
        Named::Neither => return Err(Error::Missing),
    };
    let input = [(name, Some(id)), ("expectedThreadId", expected)];
    let input = Object::from_iter(input).into();
    let target = Target::get(call, &input).await?;
    target.assert_shown(&input)?;
    Ok(target)
}

fn told(message: &str) -> Response<Body> {
    refuse(StatusCode::BAD_REQUEST, message)
}

/// Writes the body to the disk, or says what is wrong with it.
async fn receive(
    call: &Call,
    body: Incoming,
    kind: &'static str,
) -> Result<Result<Stored, Response<Body>>, Error> {
    let most = call.services.site.upload_bytes;
    let mut writing = call.services.files.write(&call.actor.space_id).await?;
    let (mut body, expired) = Deadline::new(body, BODY_LIMIT);
    let (mut size, mut hash) = (0, Sha256::new());
    while let Some(frame) = body.frame().await {
        let Ok(frame) = frame else {
            // Nobody sees the answer to a client that left, only the log does.
            let status = match expired.load(Ordering::Acquire) {
                true => StatusCode::REQUEST_TIMEOUT,
                false => CLIENT_LEFT,
            };
            return Ok(Err(refuse(status, "The request body did not arrive.")));
        };
        let Ok(chunk) = frame.into_data() else {
            continue;
        };
        size += chunk.len();
        if size > most {
            return Ok(Err(told(&too_large(most))));
        }
        hash.update(&chunk);
        writing.push(&chunk).await?;
    }
    if size == 0 {
        return Ok(Err(told("Attachment content is empty")));
    }
    Ok(Ok(Stored {
        key: writing.finish().await?,
        kind,
        size,
        hash: hex::encode(hash.finalize()),
    }))
}

/// Keeps the body as a file of the chat the address names.
pub async fn upload(call: &Call, request: Request<Incoming>) -> Result<Response<Body>, Error> {
    let (head, body) = request.into_parts();
    let query = Query::of(&head.uri);
    // The name comes in a header, so it stays out of the logs of addresses.
    let name = joined(&head.headers, FILE_NAME).unwrap_or_default();
    let name = decode_component(&name).unwrap_or_default();
    let name = trim(&name);
    let reported = trim(query.get("mimeType").unwrap_or_default());
    let nonce = query.get("clientNonce");
    let pointed = query.get("pointSource") == Some("1");
    let plain = joined(&head.headers, CONTENT_TYPE).as_deref() == Some("application/octet-stream");
    let named = query.target().filter(|named| {
        // The kind of body also keeps the form of another site from uploading.
        plain
            && !matches!(named, Named::Neither)
            && !name.is_empty()
            && !name.contains('\0')
            && length(name) <= NAME_MAX
            && !reported.is_empty()
            && (!pointed || reported == "image/png")
            && nonce.is_none_or(|nonce| length(nonce) <= NONCE_MAX)
    });
    let Some(named) = named else {
        return Ok(told("Invalid attachment upload."));
    };
    let most = call.services.site.upload_bytes;
    let declared = head.headers.get(CONTENT_LENGTH);
    let declared = declared.and_then(|length| length.to_str().ok()?.parse::<usize>().ok());
    if declared.is_some_and(|declared| declared > most) {
        return Ok(refuse(StatusCode::PAYLOAD_TOO_LARGE, &too_large(most)));
    }
    let expected = query.get("expectedThreadId");
    let target = chat(call, named, expected).await?;
    let upload = Upload {
        bot: target.first_bot()?,
        group: query.get("groupId"),
        name,
        description: None,
        nonce,
        expected,
        alone: pointed,
        pointed,
    };
    if pointed {
        point::assert_upload(&call.db, call, &upload).await?;
    }
    let begun = begin(call, &upload).await?;
    let (file, replayed) = match begun.earlier {
        Some(file) => (file, true),
        None => {
            let Some(kind) = kept_type(name, reported) else {
                return Ok(told(&unsupported(reported)));
            };
            let stored = match receive(call, body, kind).await? {
                Ok(stored) => stored,
                Err(refused) => return Ok(refused),
            };
            let kept = keep(call, &upload, begun.member.as_deref(), stored).await?;
            (kept.file, kept.replayed)
        }
    };
    let signals = &call.services.signals;
    signals.space_changed(&call.actor.space_id, "artifacts");
    let mut shown = file.shown();
    if replayed {
        shown.insert("replayed", true);
    }
    let mut response = json(StatusCode::OK, &Value::from(shown).into());
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

/// The file piece by piece. The answer has begun by then, so only the log can tell of a failure.
fn pieces(call: &Call, first: Option<Bytes>, file: Reading) -> Body {
    let log = call.services.log.clone();
    let rest = try_unfold(file, move |mut file| {
        let log = log.clone();
        inherit(async move {
            match file.next().await {
                Ok(piece) => Ok(piece.map(|piece| (piece, file))),
                Err(error) => {
                    log.error("artifact download failed", &error, &[]);
                    Err(BoxError::from(error))
                }
            }
        })
    });
    streamed(iter(first.map(Ok)).chain(rest))
}

/// Gives a file of the bot or group the address names, or of the Space when it names neither.
pub async fn download(
    call: &Call,
    id: &str,
    address: &Uri,
    headers: &HeaderMap,
) -> Result<Response<Body>, Error> {
    let query = Query::of(address);
    let named = query.target().filter(|_| !id.contains('\0'));
    let Some(named) = named else {
        return Ok(told("Invalid artifact request."));
    };
    if !matches!(named, Named::Neither) {
        chat(call, named, None).await?;
    }
    let file: Artifact = find(call, id, named).await?;
    let tag = match file.hash.as_str() {
        "" => &file.id,
        hash => hash,
    };
    let known = joined(headers, IF_NONE_MATCH).is_some_and(|known| names(&known, tag));
    let mut response = if known {
        let mut response = Response::new(empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        response
    } else {
        let mut reading = file.open(call).await?;
        // The first piece is read before the answer begins, so a file that is gone or cannot be
        // opened is told as that.
        let first = reading.next().await?;
        Response::new(pieces(call, first, reading))
    };
    let header = |text: &str| {
        let value = HeaderValue::from_str(text);
        value.map_err(|_| Failure::new("The file cannot be named in a header"))
    };
    let own = response.headers_mut();
    if !known {
        own.insert(CONTENT_TYPE, header(&file.kind)?);
        // Lets a client tell a complete file from a connection that closed early.
        own.insert(CONTENT_LENGTH, file.size.into());
        own.insert(CONTENT_DISPOSITION, HeaderValue::from_static("attachment"));
        let policy = HeaderValue::from_static("default-src 'none'; sandbox");
        own.insert(CONTENT_SECURITY_POLICY, policy);
    }
    own.insert(CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    own.insert(VARY, HeaderValue::from_static("Cookie, Authorization"));
    own.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    own.insert(ETAG, header(&format!("\"{tag}\""))?);
    Ok(response)
}
