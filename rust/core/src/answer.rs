//! What the services answer with, and how they read what they are sent.

use std::sync::atomic::Ordering;
use std::time::Duration;

use bytes::Bytes;
use http::header::{CONNECTION, CONTENT_LENGTH, CONTENT_TYPE};
use http::{HeaderMap, HeaderValue, Response, StatusCode};
use http_body_util::LengthLimitError;
use hyper::body::Incoming;
use serde_json::{Value, json};

use crate::body::{Body, Deadline, full, read_limited};

/// How long a body may take to arrive.
pub const BODY_LIMIT: Duration = Duration::from_secs(300);

fn respond(status: StatusCode, kind: &'static str, body: impl Into<Bytes>) -> Response<Body> {
    let mut response = Response::new(full(body));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    response
}

pub fn text(status: StatusCode, body: impl Into<Bytes>) -> Response<Body> {
    respond(status, "text/plain; charset=UTF-8", body)
}

pub fn json(status: StatusCode, body: &Value) -> Response<Body> {
    respond(status, "application/json", body.to_string())
}

/// Answers with an error the caller is told.
pub fn refuse(status: StatusCode, error: &str) -> Response<Body> {
    json(status, &json!({ "error": error }))
}

pub const TOO_LARGE: &str = "Request body is too large.";

/// The whole body, before anything is done for it. A longer one is refused with `too_large`.
pub async fn read_body(
    headers: &HeaderMap,
    body: Incoming,
    limit: usize,
    too_large: &str,
) -> Result<Bytes, Response<Body>> {
    let too_large = || refuse(StatusCode::PAYLOAD_TOO_LARGE, too_large);
    let declared = headers.get(CONTENT_LENGTH);
    let declared = declared.and_then(|length| length.to_str().ok()?.parse::<u64>().ok());
    if declared.is_some_and(|declared| declared > limit as u64) {
        return Err(too_large());
    }
    let (body, expired) = Deadline::new(body, BODY_LIMIT);
    read_limited(body, limit).await.map_err(|error| {
        if error.is::<LengthLimitError>() {
            return too_large();
        }
        let status = if expired.load(Ordering::Acquire) {
            StatusCode::REQUEST_TIMEOUT
        } else {
            StatusCode::BAD_REQUEST
        };
        let mut response = refuse(status, "The request body did not arrive.");
        let close = HeaderValue::from_static("close");
        response.headers_mut().insert(CONNECTION, close);
        response
    })
}
