//! Signs in to an app on another device, where the member enters a code. Mirrors
//! `apps/api/src/integrations/mcp-device-flow.ts`.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use http::header::{ACCEPT, CONTENT_TYPE, HeaderValue};
use http::{HeaderMap, Method};
use rakazo_contract::value::{Object, Value};
use rakazo_core::body::full;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::fetch::Answered;
use rakazo_core::js;
use rakazo_core::sealed::{self, Key};
use rakazo_core::secrets::Secret;
use rakazo_db::value::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;
use url::form_urlencoded::Serializer;

use crate::auth::session::Actor;
use crate::integrations::presets::{self, DeviceFlow, Preset};
use crate::models::outside::{Asker, ask, read, request};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::blocks::present;

const LIMIT: Duration = Duration::from_secs(15);
const MOST_BYTES: usize = 1_000_000;
const GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// A sign-in that is under way, which its member's app keeps and only this server reads.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    preset_id: String,
    device_code: String,
    expires_at: i64,
}

/// Seals sign-ins.
pub struct DeviceFlows(Key);

impl DeviceFlows {
    /// The TypeScript API has the same key, so that each opens what the other sealed.
    pub fn new(secret: &Secret) -> Result<Self, Failure> {
        let mac = Hmac::<Sha256>::new_from_slice(secret.reveal().as_bytes());
        let mut mac = mac.map_err(|error| Failure::of(&error))?;
        mac.update(b"mcp-device-flow");
        let own = hex::encode(mac.finalize().into_bytes());
        let key = Sha256::digest(format!("{own}\0mcp-device-flow-key"));
        Ok(Self(Key::new(key.into())))
    }

    fn record(actor: &Actor) -> String {
        format!("{}:{}", actor.user_id, actor.space_id)
    }

    fn seal(&self, session: &Session, actor: &Actor) -> Result<String, Failure> {
        let text = serde_json::to_string(session)?;
        let sealed = sealed::seal(&self.0, &text, Self::record(actor).as_bytes())?;
        Ok(URL_SAFE_NO_PAD.encode(sealed))
    }

    fn open(&self, token: &str, actor: &Actor) -> Option<Session> {
        let sealed = URL_SAFE_NO_PAD.decode(token).ok()?;
        let text = sealed::open(&self.0, &sealed, Self::record(actor).as_bytes()).ok()?;
        serde_json::from_str(&text).ok()
    }
}

fn unavailable(message: String) -> Error {
    ClientError::new(Kind::ServiceUnavailable, message).into()
}

/// An app that can be signed in to this way here.
async fn offered(
    call: &Call,
    id: &str,
) -> Result<Option<(&'static Preset, &'static DeviceFlow)>, Error> {
    let presets = presets::offered(call).await?;
    let preset = presets.into_iter().find(|(preset, _)| preset.id == id);
    let preset = preset.filter(|(preset, _)| preset.url.is_some());
    Ok(preset.and_then(|(preset, _)| Some((preset, preset.device_flow.as_ref()?))))
}

async fn post(call: &Call, url: &str, fields: &[(&str, &str)]) -> Result<Answered, Failure> {
    let headers = HeaderMap::from_iter([
        (ACCEPT, HeaderValue::from_static("application/json")),
        (
            CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        ),
    ]);
    let body = Serializer::new(String::new()).extend_pairs(fields).finish();
    let mut request = request(url, headers, full(body))?;
    *request.method_mut() = Method::POST;
    let client = &call.services.outside.plain;
    ask(&Asker::of(call), client, request, LIMIT, MOST_BYTES).await
}

/// What an answer says, or nothing where it cannot be read.
async fn said(call: &Call, label: &str, answer: Answered) -> Value {
    let read = async { read(&answer.body?) };
    let said = call.services.log.best_effort(label, read).await;
    said.unwrap_or(Value::Undefined)
}

fn word<'a>(said: &'a Value, name: &str) -> Option<&'a str> {
    said.at(name).as_str().filter(|word| !word.is_empty())
}

/// A whole number over zero, which can be written as a text, or `usual` where none is given.
fn count(said: &Value, name: &str, usual: Option<i64>) -> Result<Option<i64>, ()> {
    let count = match said.at(name) {
        Value::Undefined => return Ok(usual),
        Value::Number(count) => Some(*count),
        Value::String(count) => js::finite_number(count),
        Value::Bool(true) => Some(1.0),
        _ => None,
    };
    let count = count.and_then(js::safe_integer).filter(|count| *count > 0);
    count.map(Some).ok_or(())
}

fn secure_address(address: &str) -> Option<String> {
    let address = js::trim(address);
    let url = Url::parse(address).ok()?;
    (url.scheme() == "https").then(|| address.to_owned())
}

/// Asks an app for a code that the member enters there.
pub async fn begin(call: &Call, preset: &str) -> Result<Value, Error> {
    let Some((preset, flow)) = offered(call, preset).await? else {
        let message = "Device sign-in is not available for this app.";
        return Err(ClientError::new(Kind::NotFound, message).into());
    };
    let mut fields = vec![("client_id", &*flow.client_id)];
    fields.extend(flow.scope.as_deref().map(|scope| ("scope", scope)));
    let answer = post(call, &flow.authorization_endpoint, &fields).await?;
    if !answer.status.is_success() {
        let message = format!("Could not start {} sign-in.", preset.name);
        return Err(unavailable(message));
    }
    let said = said(call, "parse device flow begin response", answer).await;
    let begun = || {
        let ends_in = count(&said, "expires_in", Some(900)).ok()??;
        let interval = count(&said, "interval", Some(5)).ok()??;
        let address = secure_address(word(&said, "verification_uri")?)?;
        let codes = (word(&said, "device_code")?, word(&said, "user_code")?);
        Some((codes, address, ends_in, interval))
    };
    let Some(((device_code, user_code), address, ends_in, interval)) = begun() else {
        let message = format!("{} returned an unexpected sign-in response.", preset.name);
        return Err(unavailable(message));
    };
    let session = Session {
        preset_id: preset.id.clone(),
        device_code: device_code.to_owned(),
        expires_at: Timestamp::now()
            .0
            .saturating_add(ends_in.saturating_mul(1_000)),
    };
    let token = call.services.device_flows.seal(&session, &call.actor)?;
    let begun = Object::from_iter([
        ("sessionToken", Value::from(token)),
        ("userCode", user_code.into()),
        ("verificationUri", address.into()),
        ("expiresIn", ends_in.into()),
        ("interval", interval.into()),
    ]);
    Ok(begun.into())
}

/// How far a sign-in is.
pub enum Outcome {
    /// What to tell the app, which asks again unless it is over.
    Told(Value),
    /// The member let this server in with this token.
    Allowed(&'static Preset, String),
}

/// Asks an app whether the member entered their code.
pub async fn poll(call: &Call, token: &str) -> Result<Outcome, Error> {
    let session = call.services.device_flows.open(token, &call.actor);
    let whole = |session: &Session| {
        !session.preset_id.is_empty() && !session.device_code.is_empty() && session.expires_at > 0
    };
    let Some(session) = session.filter(whole) else {
        let message = "Invalid sign-in session.";
        return Err(ClientError::new(Kind::BadRequest, message).into());
    };
    let told = |status: &str, interval: Option<i64>| {
        let interval = interval.map_or(Value::Undefined, Value::from);
        let told = present([("status", status.into()), ("interval", interval)]);
        Ok(Outcome::Told(told.into()))
    };
    if Timestamp::now().0 >= session.expires_at {
        return told("expired", None);
    }
    let Some((preset, flow)) = offered(call, &session.preset_id).await? else {
        let message = "This integration is not available.";
        return Err(ClientError::new(Kind::NotFound, message).into());
    };
    let fields = [
        ("client_id", &*flow.client_id),
        ("device_code", &*session.device_code),
        ("grant_type", GRANT),
    ];
    let answer = post(call, &flow.token_endpoint, &fields).await?;
    let said = said(call, "parse device flow poll response", answer).await;
    let missing = |value: &Value| value.is_undefined();
    let (token, error) = (said.at("access_token"), said.at("error"));
    let is_whole = said.as_object().is_some()
        && (missing(token) || word(&said, "access_token").is_some())
        && (missing(error) || error.as_str().is_some());
    let interval = count(&said, "interval", None);
    let (true, Ok(interval)) = (is_whole, interval) else {
        let message = format!("Could not verify {} sign-in.", preset.name);
        return Err(unavailable(message));
    };
    if let Some(token) = token.as_str() {
        return Ok(Outcome::Allowed(preset, token.to_owned()));
    }
    match error.as_str() {
        Some("authorization_pending") => told("pending", None),
        Some("slow_down") => told("slow_down", interval),
        Some("expired_token") => told("expired", None),
        Some("access_denied") => told("denied", None),
        _ => {
            let message = format!("Could not complete {} sign-in.", preset.name);
            Err(unavailable(message))
        }
    }
}
