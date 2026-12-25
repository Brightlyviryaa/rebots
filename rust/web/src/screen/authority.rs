//! Asks the API whether a screen capability is still good. Every answer but a clear yes refuses.

use std::time::Duration;

use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{HeaderValue, Method, Request, StatusCode, Uri};
use serde_json::Value;

use super::Refusal;
use super::target::Target;
use crate::config::Settings;
use rakazo_core::body::{full, read_limited};
use rakazo_core::upstream::HttpClient;

const TIMEOUT: Duration = Duration::from_secs(2);
const MAX_ANSWER_BYTES: usize = 256 * 1024;

/// What a recheck of an open screen found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Check {
    Allowed,
    Denied,
    Unavailable,
}

pub struct Authority {
    client: HttpClient,
    endpoint: Uri,
    authorization: HeaderValue,
}

impl Authority {
    pub fn new(settings: &Settings, client: HttpClient) -> Result<Self, http::Error> {
        let mut authorization =
            HeaderValue::from_str(&format!("Bearer {}", settings.screen_proxy_secret.reveal()))?;
        authorization.set_sensitive(true);
        let endpoint = Uri::builder()
            .scheme(settings.api.scheme.clone())
            .authority(settings.api.authority.clone())
            .path_and_query("/api/internal/screen-target")
            .build()?;
        Ok(Self {
            client,
            endpoint,
            authorization,
        })
    }

    pub async fn resolve(&self, path: &str) -> Result<Target, Refusal> {
        if !path.starts_with("/novnc/session/") {
            return Err(Refusal::InvalidPath);
        }
        tokio::time::timeout(TIMEOUT, self.ask(path))
            .await
            .unwrap_or(Err(Refusal::Unavailable))
    }

    async fn ask(&self, path: &str) -> Result<Target, Refusal> {
        let body = serde_json::json!({ "path": path }).to_string();
        let request = Request::builder()
            .method(Method::POST)
            .uri(self.endpoint.clone())
            .header(AUTHORIZATION, self.authorization.clone())
            .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
            .body(full(body))
            .map_err(|_| Refusal::Unavailable)?;
        let response = self
            .client
            .request(request)
            .await
            .map_err(|_| Refusal::Unavailable)?;
        let status = response.status();
        if !status.is_success() {
            // The authority refuses with 403. A redirect is never followed, and a server error,
            // timeout or rate limit is it being down.
            let unavailable = status.is_server_error()
                || matches!(
                    status,
                    StatusCode::REQUEST_TIMEOUT
                        | StatusCode::TOO_MANY_REQUESTS
                        | StatusCode::MOVED_PERMANENTLY
                        | StatusCode::FOUND
                        | StatusCode::SEE_OTHER
                        | StatusCode::TEMPORARY_REDIRECT
                        | StatusCode::PERMANENT_REDIRECT
                );
            return Err(if unavailable {
                Refusal::Unavailable
            } else {
                Refusal::Rejected
            });
        }
        let answer = read_limited(response.into_body(), MAX_ANSWER_BYTES)
            .await
            .map_err(|_| Refusal::Unavailable)?;
        serde_json::from_slice::<Value>(&answer)
            .ok()
            .and_then(|answer| Target::parse(&answer))
            .ok_or(Refusal::InvalidResponse)
    }

    /// Rechecks the capability an open screen started with. Only the same target counts as a yes.
    pub async fn check(&self, path: &str, opened: &Target) -> Check {
        match self.resolve(path).await {
            Ok(target) if target.is_same_screen(opened) => Check::Allowed,
            Err(Refusal::Unavailable) => Check::Unavailable,
            _ => Check::Denied,
        }
    }
}
