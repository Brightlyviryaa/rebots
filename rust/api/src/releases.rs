//! How far this server is behind the newest release. Mirrors
//! `packages/adapters/src/server/release-freshness.ts`.

use std::time::Duration;

use http::header::{ACCEPT, HeaderValue, USER_AGENT};
use http::{Request, Uri};
use rakazo_contract::value::{Object, Value};
use rakazo_core::body::empty;
use rakazo_core::dates::instant;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::fetch;
use rakazo_core::js::parse_json;
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::rpc::Services;

const API: &str = "https://api.github.com/repos/elie222/rakazo";
const DAY: i64 = 24 * 60 * 60 * 1000;
/// Releases come out every few days, so two weeks behind means fixes the server lacks.
const BEHIND: i64 = 14;
/// How long an answer holds, also none, so that looking at the page never asks again and again.
const HOLDS: Duration = Duration::from_secs(6 * 60 * 60);
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_ANSWER: usize = 512 * 1024;

/// What GitHub said last, and until when to believe it.
#[derive(Default)]
pub struct Releases(Mutex<Option<(Instant, Option<Object>)>>);

async fn read(services: &Services, path: &str) -> Result<Value, Failure> {
    let mut request = Request::new(empty());
    let uri = format!("{API}{path}").parse::<Uri>();
    *request.uri_mut() = uri.map_err(|error| Failure::of(&error))?;
    let headers = request.headers_mut();
    let json = HeaderValue::from_static("application/vnd.github+json");
    headers.insert(ACCEPT, json);
    headers.insert(USER_AGENT, HeaderValue::from_static("Rakazo"));
    let answer = fetch(&services.client, request, TIMEOUT, MAX_ANSWER).await?;
    if !answer.status.is_success() {
        let status = answer.status.as_u16();
        return Err(Failure::new(format!("release lookup answered {status}")));
    }
    let body = answer.body?;
    parse_json(&String::from_utf8_lossy(&body)).map_err(|error| Failure::of(&error))
}

fn is_stable(tag: &str) -> bool {
    let numbers = tag.strip_prefix('v').map(|tag| tag.split('.'));
    let whole = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    numbers.is_some_and(|numbers| numbers.clone().count() == 3 && numbers.into_iter().all(whole))
}

/// The newest release, when this server's commit is weeks older.
fn behind(latest: &Value, running: &Value) -> Option<Object> {
    let tag = latest
        .at("tag_name")
        .as_str()
        .filter(|tag| is_stable(tag))?;
    let released = instant(latest.at("published_at").as_str()?)?;
    let built = instant(running.at("committer").at("date").as_str()?)?;
    let days = (released - built).div_euclid(DAY);
    #[allow(clippy::cast_precision_loss)]
    let days_behind = days as f64;
    (days >= BEHIND).then(|| {
        [
            ("latestRelease", Value::from(tag)),
            ("daysBehind", days_behind.into()),
        ]
        .into_iter()
        .collect()
    })
}

impl Releases {
    /// How far behind the server is, or nothing when it is current, was built from a commit of its
    /// own, or GitHub did not answer.
    pub async fn behind(&self, services: &Services) -> Option<Object> {
        let site = &services.site;
        let revision = site.revision.as_ref().filter(|_| site.checks_releases)?;
        let revision = revision.to_lowercase();
        if revision.len() != 40 || !revision.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let mut last = self.0.lock().await;
        if let Some((until, answer)) = &*last
            && *until > Instant::now()
        {
            return answer.clone();
        }
        let commit = format!("/git/commits/{revision}");
        let found = async {
            let latest = read(services, "/releases/latest");
            let (latest, running) = tokio::try_join!(latest, read(services, &commit))?;
            Ok(behind(&latest, &running))
        };
        let label = "check for a newer release";
        let answer = services.log.best_effort(label, found).await.flatten();
        *last = Some((Instant::now() + HOLDS, answer.clone()));
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_weeks_behind_a_stable_release_is_told() {
        let days = |tag: &str, built: &str| {
            let latest = format!(r#"{{"tag_name":"{tag}","published_at":"2026-03-31T00:00:00Z"}}"#);
            let running = format!(r#"{{"committer":{{"date":"{built}"}}}}"#);
            let [latest, running] = [latest, running].map(|text| parse_json(&text).unwrap());
            behind(&latest, &running).and_then(|it| it.get("daysBehind")?.as_number())
        };
        assert_eq!(days("v1.2.3", "2026-03-01T00:00:00Z"), Some(30.0));
        assert_eq!(days("v1.2.3", "2026-03-17T00:00:01Z"), None);
        assert_eq!(days("v1.2.3-rc.1", "2026-03-01T00:00:00Z"), None);
        assert_eq!(days("v1.2.3", "someday"), None);
    }
}
