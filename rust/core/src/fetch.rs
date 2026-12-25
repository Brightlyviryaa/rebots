//! Asking other services over HTTP, with a limit on the time and size of what they answer.

use std::time::Duration;

use bytes::Bytes;
use http::{Request, StatusCode};
use tokio::time::{Instant, timeout_at};

use crate::body::{Body, read_limited};
use crate::failure::Failure;
use crate::upstream::HttpClient;

/// An answer whose body may have failed to arrive.
pub struct Answered {
    pub status: StatusCode,
    pub body: Result<Bytes, Failure>,
}

/// Sends a request and reads its answer to the end, all of it within `limit`.
pub async fn fetch(
    client: &HttpClient,
    request: Request<Body>,
    limit: Duration,
    max_bytes: usize,
) -> Result<Answered, Failure> {
    let end = Instant::now() + limit;
    let late = |_| Failure::new("The operation was aborted due to timeout");
    let answer = timeout_at(end, client.request(request))
        .await
        .map_err(late)?
        .map_err(|error| Failure::of(&error))?;
    let status = answer.status();
    let body = match timeout_at(end, read_limited(answer.into_body(), max_bytes)).await {
        Ok(read) => read.map_err(|error| Failure::of(error.as_ref())),
        Err(elapsed) => Err(late(elapsed)),
    };
    Ok(Answered { status, body })
}
