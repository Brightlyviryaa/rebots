//! Asking other services over HTTP, with a limit on the time and size of what they answer.

use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, Request, StatusCode};
use http_body_util::LengthLimitError;
use tokio::time::{Instant, timeout_at};

use crate::body::{Body, read_limited};
use crate::egress::Refused;
use crate::failure::Failure;
use crate::upstream::HttpClient;

/// An answer whose body may have failed to arrive.
pub struct Answered {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Result<Bytes, Failure>,
}

/// Ports of services that are not for the web, as the Fetch standard blocks them. Asking one could
/// have it take a request for something else, such as a message to send.
const BLOCKED: [u16; 82] = [
    1, 7, 9, 11, 13, 15, 17, 19, 20, 21, 22, 23, 25, 37, 42, 43, 53, 69, 77, 79, 87, 95, 101, 102,
    103, 104, 109, 110, 111, 113, 115, 117, 119, 123, 135, 137, 139, 143, 161, 179, 389, 427, 465,
    512, 513, 514, 515, 526, 530, 531, 532, 540, 548, 554, 556, 563, 587, 601, 636, 989, 990, 993,
    995, 1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668,
    6669, 6679, 6697, 10080,
];

pub fn is_blocked_port(port: u16) -> bool {
    BLOCKED.contains(&port)
}

/// The name of a failure to connect because the address must not be asked.
pub const REFUSED: &str = "EgressRefused";

/// The names of an answer that took too long, and of one that is too long.
pub const LATE: &str = "TimeoutError";
pub const TOO_LONG: &str = "TooLong";

/// Why no answer came. A host that must not be asked is told apart, and named by its code.
pub(crate) fn failed(error: &(dyn std::error::Error + 'static)) -> Failure {
    let mut cause = Some(error);
    while let Some(error) = cause {
        if let Some(refused) = error.downcast_ref::<Refused>() {
            return Failure::named(REFUSED, refused.reason).with_code(&refused.host);
        }
        cause = error.source();
    }
    Failure::of(error)
}

/// Why a service gave no answer, as Node's `fetch` says it. A limit on time stays one.
pub fn unreached(failure: Failure) -> Failure {
    match failure.is(LATE) {
        true => failure,
        false => Failure::new("fetch failed").caused_by(failure),
    }
}

/// Sends a request and reads its answer to the end, all of it within `limit`.
pub async fn fetch(
    client: &HttpClient,
    request: Request<Body>,
    limit: Duration,
    max_bytes: usize,
) -> Result<Answered, Failure> {
    let port = request.uri().port_u16();
    if port.is_some_and(is_blocked_port) {
        return Err(Failure::new("fetch failed").caused_by(Failure::new("bad port")));
    }
    let end = Instant::now() + limit;
    let late = |_| Failure::named(LATE, "The operation was aborted due to timeout");
    let answer = timeout_at(end, client.request(request))
        .await
        .map_err(late)?
        .map_err(|error| failed(&error))?;
    let (head, body) = answer.into_parts();
    let body = match timeout_at(end, read_limited(body, max_bytes)).await {
        Ok(read) => read.map_err(|error| match error.downcast::<LengthLimitError>() {
            Ok(error) => Failure::named(TOO_LONG, error.to_string()),
            Err(error) => Failure::of(error.as_ref()),
        }),
        Err(elapsed) => Err(late(elapsed)),
    };
    Ok(Answered {
        status: head.status,
        headers: head.headers,
        body,
    })
}
