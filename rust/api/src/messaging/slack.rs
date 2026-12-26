//! Adding the bot to a Slack workspace, which its owner allows at Slack. Mirrors
//! `packages/adapters/src/providers/messaging/slack/slack-install-provider.ts`.

use std::time::Duration;

use http::header::CONTENT_TYPE;
use http::{HeaderMap, HeaderValue, Method};
use rakazo_contract::value::Value;
use rakazo_core::body::full;
use rakazo_core::failure::Failure;
use rakazo_core::fetch::{fetch, unreached};
use rakazo_core::secrets::Secret;
use rakazo_core::upstream::HttpClient;
use url::form_urlencoded::Serializer;

use crate::models::outside::{json, request};

const LIMIT: Duration = Duration::from_secs(15);
const MOST_BYTES: usize = 64 * 1024;
const FAILED: &str = "Slack workspace authorization failed";

const SCOPES: [&str; 15] = [
    "app_mentions:read",
    "chat:write",
    "channels:read",
    "channels:history",
    "groups:read",
    "groups:history",
    "im:read",
    "im:write",
    "im:history",
    "mpim:read",
    "mpim:history",
    "users:read",
    "reactions:write",
    "files:read",
    "files:write",
];

/// The app that Slack knows this server by.
pub struct Slack {
    pub client: String,
    pub secret: Secret,
    /// Where Slack sends people back to.
    pub back: String,
}

/// A workspace whose owner let the bot in.
pub struct Allowed {
    pub workspace: String,
    pub name: String,
    pub token: Secret,
    pub owner: Option<String>,
}

impl Slack {
    pub fn address(&self, state: &str) -> String {
        let query = Serializer::new(String::new())
            .append_pair("client_id", &self.client)
            .append_pair("scope", &SCOPES.join(","))
            .append_pair("redirect_uri", &self.back)
            .append_pair("state", state)
            .finish();
        format!("https://slack.com/oauth/v2/authorize?{query}")
    }

    /// Trades the code Slack sent the owner back with. Nothing where the owner has to start over.
    pub async fn exchange(
        &self,
        client: &HttpClient,
        code: &str,
    ) -> Result<Option<Allowed>, Failure> {
        let form = Serializer::new(String::new())
            .append_pair("client_id", &self.client)
            .append_pair("client_secret", self.secret.reveal())
            .append_pair("redirect_uri", &self.back)
            .append_pair("code", code)
            .finish();
        let mut headers = HeaderMap::new();
        let kind = HeaderValue::from_static("application/x-www-form-urlencoded;charset=UTF-8");
        headers.insert(CONTENT_TYPE, kind);
        let place = "https://slack.com/api/oauth.v2.access";
        let mut asked = request(place, headers, full(form))?;
        *asked.method_mut() = Method::POST;
        let answered = fetch(client, asked, LIMIT, MOST_BYTES).await;
        let answered = answered.map_err(unreached)?;
        let failed = || Failure::new(FAILED);
        if !answered.status.is_success() {
            return Err(failed());
        }
        let answer = answered.body.ok().and_then(|body| json(&body));
        let answer = answer.unwrap_or_default();
        if !answer.at("ok").is_truthy() {
            let error = answer.at("error").as_str();
            let is_over = matches!(error, Some("invalid_code" | "code_already_used"));
            return match answer.at("ok") {
                Value::Bool(false) if is_over => Ok(None),
                _ => Err(failed()),
            };
        }
        // A whole organization of workspaces would have to be kept in another way.
        if answer.at("is_enterprise_install").is_truthy() {
            return Ok(None);
        }
        // Tokens that change are a setting of the app that is not supported here.
        if answer.at("refresh_token").is_truthy() {
            return Err(failed());
        }
        let text = |value: &Value| {
            let text = value.as_str().filter(|text| !text.is_empty());
            text.map(str::to_owned)
        };
        let team = answer.at("team");
        let name = match team.at("name") {
            name if name.is_nullish() => "Slack",
            name => name.as_str().ok_or_else(failed)?,
        };
        Ok(Some(Allowed {
            workspace: text(team.at("id")).ok_or_else(failed)?,
            name: name.to_owned(),
            token: Secret::new(text(answer.at("access_token")).ok_or_else(failed)?),
            owner: text(answer.at("authed_user").at("id")),
        }))
    }
}
