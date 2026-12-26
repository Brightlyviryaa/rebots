//! What the people who write to a Telegram bot call it, which Telegram says. Mirrors
//! `TelegramAdapterWithLinkAddresses` in `packages/adapters/src/providers/messaging/telegram`.

use std::time::Duration;

use http::header::CONTENT_TYPE;
use http::{HeaderMap, HeaderValue, Method};
use rakazo_core::body::full;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::fetch;
use rakazo_core::js::trim;
use rakazo_core::logging::Logger;
use rakazo_core::secrets::Secret;
use rakazo_core::upstream::HttpClient;
use tokio::sync::Mutex;
use tokio::time::Instant;
use url::Url;

use crate::models::outside::{read, request};

const PLACE: &str = "https://api.telegram.org";
const LIMIT: Duration = Duration::from_secs(10);
/// More than Telegram ever says about a bot.
const MOST_BYTES: usize = 1024 * 1024;
const KEPT: Duration = Duration::from_secs(300);
/// How long until it is asked again when it named nobody.
const AGAIN: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Known {
    address: Option<String>,
    until: Option<Instant>,
}

pub struct Telegram {
    /// Holds the token, so it must not be told anyone.
    place: Secret,
    known: Mutex<Known>,
}

/// A bot's name as people write it, where it is one that can be written to.
fn address(name: &str, log: &Logger) -> Option<String> {
    let name = trim(name);
    if name.is_empty() {
        return None;
    }
    let name = name.strip_prefix('@').unwrap_or(name);
    let is_known = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let is_name = (5..=32).contains(&name.len())
        && name.starts_with(|first: char| first.is_ascii_alphabetic())
        && name.bytes().all(is_known);
    if !is_name {
        log.warn("ignoring invalid Telegram bot username", &[]);
        return None;
    }
    Some(format!("@{name}"))
}

impl Telegram {
    pub fn new(place: Option<String>, token: &str) -> Self {
        let place = place.as_deref().unwrap_or(PLACE).trim_end_matches('/');
        Self {
            place: Secret::new(format!("{place}/bot{token}/getMe")),
            known: Mutex::default(),
        }
    }

    async fn ask(&self, client: &HttpClient, log: &Logger) -> Result<Option<String>, Failure> {
        let place = Url::parse(self.place.reveal()).map_err(|error| Failure::of(&error))?;
        let mut headers = HeaderMap::new();
        let json = HeaderValue::from_static("application/json");
        headers.insert(CONTENT_TYPE, json);
        let mut asked = request(place.as_str(), headers, full("{}"))?;
        *asked.method_mut() = Method::POST;
        let answered = fetch(client, asked, LIMIT, MOST_BYTES).await?;
        let answer = read(&answered.body?)?;
        let is_good = answered.status.is_success();
        let named = answer.at("result");
        if !is_good || !answer.at("ok").is_truthy() || named.is_undefined() {
            return Err(Failure::new("Telegram named nobody"));
        }
        let name = named.at("username").as_str();
        Ok(name.and_then(|name| address(name, log)))
    }

    /// Those who ask while Telegram is being asked wait for what it says.
    pub async fn address(
        &self,
        client: &HttpClient,
        log: &Logger,
    ) -> Result<Option<String>, Failure> {
        let mut known = self.known.lock().await;
        if known.until.is_some_and(|until| Instant::now() < until) {
            return Ok(known.address.clone());
        }
        let asked = self.ask(client, log).await;
        known.address = asked.as_ref().ok().cloned().flatten();
        let kept = if known.address.is_some() { KEPT } else { AGAIN };
        known.until = Some(Instant::now() + kept);
        // Why it failed could hold the token.
        asked.map_err(|_| Failure::new("Messaging link address unavailable"))
    }
}
