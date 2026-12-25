//! One line per request, as `packages/logging/src/hono.ts` writes it.

use std::convert::Infallible;
use std::time::Instant;

use http::{HeaderMap, HeaderValue, Method, Response};
use tokio_util::sync::CancellationToken;

use super::{Correlation, Level, Logger, current, scope};
use crate::body::Body;
use crate::failure::Failure;

pub struct Answer {
    pub response: Response<Body>,
    /// The template of the route that answered. A path without one can hold credentials or personal
    /// data, so it is never logged itself.
    pub route: Option<&'static str>,
    /// What went wrong when no handler answered for it.
    pub thrown: Option<Failure>,
}

/// Runs `work` as one request: gives it an identity the caller also receives, and logs how it went.
/// `gone` tells that the client no longer waits.
pub async fn logged(
    log: &Logger,
    method: Method,
    headers: &HeaderMap,
    gone: &CancellationToken,
    work: impl Future<Output = Answer>,
) -> Response<Body> {
    let work = async { Ok::<_, Infallible>(work.await) };
    match logged_unless(log, method, headers, gone, work).await {
        Ok(response) => response,
        Err(never) => match never {},
    }
}

/// The same, unless the work hands the request to a service that logs it itself.
pub async fn logged_unless<T>(
    log: &Logger,
    method: Method,
    headers: &HeaderMap,
    gone: &CancellationToken,
    work: impl Future<Output = Result<Answer, T>>,
) -> Result<Response<Body>, T> {
    let header = |name| headers.get(name).and_then(|value| value.to_str().ok());
    let correlation = Correlation::establish(header("x-request-id"), header("traceparent"));
    let started = Instant::now();
    let mut response = scope(correlation.fields(), async {
        let answer = work.await?;
        // Answered on purpose and logged as what it is, such as a dependency that is down.
        let expected = current().bindings.contains_key("error.expected");
        if let Some(failure) = answer.thrown.as_ref().filter(|_| !expected) {
            log.error("http.request.failed", failure, &[]);
        }
        let context = current();
        let status = answer.response.status().as_u16();
        // A client that disconnected never sees the status, so its 5xx is not a server failure.
        let level = if status >= 500 && !gone.is_cancelled() && !expected {
            Level::Error
        } else if status >= 400 || context.error.is_some() {
            Level::Warn
        } else {
            Level::Info
        };
        let reported = context.bindings.contains_key("error.reported");
        #[allow(clippy::cast_possible_truncation)]
        let duration = (started.elapsed().as_secs_f64() * 1_000.0).round() as u64;
        log.emit(
            level,
            "http.request.completed",
            None,
            &[
                // Completion records stay searchable without creating a second collector issue.
                (
                    "error.report",
                    (answer.thrown.is_none() && !reported).into(),
                ),
                ("http.method", method.as_str().into()),
                ("http.route", answer.route.unwrap_or("unmatched").into()),
                ("http.status", status.into()),
                ("http.duration_ms", duration.into()),
            ],
        );
        Ok(answer.response)
    })
    .await?;
    let own = [
        ("x-request-id", correlation.request_id.clone()),
        ("traceparent", correlation.traceparent()),
    ];
    for (name, value) in own {
        if let Ok(value) = HeaderValue::from_str(&value) {
            response.headers_mut().insert(name, value);
        }
    }
    Ok(response)
}
