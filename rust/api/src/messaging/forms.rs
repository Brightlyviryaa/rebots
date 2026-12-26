//! What each chat app asks for before it is connected, and which answers it takes. Mirrors
//! `packages/adapters/src/messaging/deployment-messaging-codecs.ts` and the forms beside the two
//! Linq adapters; how the fields are shown is written there.

use std::sync::LazyLock;

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{length, trim};
use serde_json::Value as Json;
use url::Url;

use super::phones;

const LONGEST: usize = 16_384;

#[derive(Clone, Copy)]
enum Field {
    /// Text that must be given.
    Text,
    /// Text that counts as missing when it is empty.
    Extra,
    /// On or off, where it is said.
    Switch,
    Choice(&'static [&'static str]),
    /// The number of the line.
    Number,
    WebhookSecret,
    /// A second one, while the first is being replaced.
    OldWebhookSecret,
    Markets,
    Recipients,
    /// Another place of the service.
    Place,
}

type Form = (&'static str, &'static [(&'static str, Field)]);

/// In the order in which they are listed.
const FORMS: [Form; 8] = [
    (
        "slack",
        &[("botToken", Field::Text), ("signingSecret", Field::Text)],
    ),
    (
        "teams",
        &[
            ("appId", Field::Text),
            ("appPassword", Field::Text),
            ("appTenantId", Field::Text),
        ],
    ),
    (
        "telegram",
        &[
            ("botToken", Field::Text),
            ("webhookSecret", Field::Text),
            ("groups", Field::Switch),
            ("businessMode", Field::Switch),
        ],
    ),
    (
        LINQ_WHATSAPP,
        &[
            ("apiKey", Field::Text),
            ("signingSecret", Field::WebhookSecret),
            ("previousSigningSecret", Field::OldWebhookSecret),
            ("phoneNumber", Field::Number),
            ("allowedMarkets", Field::Markets),
            ("allowedRecipients", Field::Recipients),
            ("baseUrl", Field::Place),
        ],
    ),
    (
        "whatsapp",
        &[
            ("accessToken", Field::Text),
            ("phoneNumberId", Field::Text),
            ("appSecret", Field::Text),
            ("verifyToken", Field::Text),
            ("botUsername", Field::Extra),
        ],
    ),
    (
        LINQ,
        &[
            ("apiKey", Field::Text),
            ("signingSecret", Field::Text),
            ("phoneNumber", Field::Number),
            ("baseUrl", Field::Place),
        ],
    ),
    (
        "sendblue",
        &[
            ("apiKeyId", Field::Text),
            ("apiSecret", Field::Text),
            ("signingSecret", Field::Text),
            ("phoneNumber", Field::Text),
        ],
    ),
    (
        "lark",
        &[
            ("appId", Field::Text),
            ("appSecret", Field::Text),
            ("verificationToken", Field::Text),
            ("encryptKey", Field::Extra),
            ("domain", Field::Choice(&["feishu", "lark"])),
        ],
    ),
];
pub const LINQ: &str = "linq";
pub const LINQ_WHATSAPP: &str = "linq-whatsapp";

/// The apps with their names and fields, as apps show them.
static DESCRIBED: LazyLock<Vec<Json>> = LazyLock::new(|| {
    let generated = include_str!("../../generated/messaging.json");
    serde_json::from_str(generated).unwrap_or_default()
});

/// A chat app of which there can be one for the whole server.
pub fn known(provider: &str) -> Option<&'static str> {
    let form = FORMS.iter().find(|(known, _)| *known == provider);
    form.map(|(known, _)| *known)
}

pub fn all() -> impl Iterator<Item = &'static str> {
    FORMS.iter().map(|(provider, _)| *provider)
}

/// What an app needs to work, checked.
#[derive(Clone)]
pub struct Config {
    pub provider: &'static str,
    pub enabled: bool,
    /// By their names, in the order of the form.
    values: Vec<(&'static str, Value)>,
}

fn text(given: &Value) -> Result<&str, String> {
    let text = given.as_str().ok_or("Invalid input: expected string")?;
    Ok(trim(text))
}

fn needed(given: &Value) -> Result<&str, String> {
    let text = text(given)?;
    if text.is_empty() {
        return Err("Too small: expected string to have >=1 characters".into());
    }
    if length(text) > LONGEST {
        return Err("Too big: expected string to have <=16384 characters".into());
    }
    Ok(text)
}

/// The items of a list, or of one written in a text.
fn items(given: &Value) -> Result<Vec<&str>, String> {
    if let Some(text) = given.as_str() {
        return Ok(phones::items(text).collect());
    }
    let items = given.as_array().unwrap_or_default().iter();
    let items: Option<Vec<&str>> = items.map(Value::as_str).collect();
    items
        .filter(|_| given.as_array().is_some())
        .ok_or_else(|| "Invalid input".into())
}

impl Field {
    fn read(self, given: &Value, name: &str) -> Result<Option<Value>, String> {
        let is_needed = matches!(
            self,
            Self::Text | Self::Number | Self::WebhookSecret | Self::Markets
        );
        if given.is_undefined() && !is_needed {
            return Ok(None);
        }
        Ok(Some(match self {
            Self::Text => needed(given)?.into(),
            Self::Extra => {
                let text = text(given)?;
                if length(text) > LONGEST {
                    return Err("Too big".into());
                }
                if text.is_empty() {
                    return Ok(None);
                }
                text.into()
            }
            Self::Switch => match given {
                Value::Bool(_) => given.clone(),
                _ => match given.as_str() {
                    Some("on") => true.into(),
                    Some("off") => false.into(),
                    _ => return Err("Invalid input".into()),
                },
            },
            Self::Choice(choices) => {
                let is_known = given.as_str().is_some_and(|given| choices.contains(&given));
                if !is_known {
                    return Err("Invalid option".into());
                }
                given.clone()
            }
            Self::Number => {
                let number = phones::number(text(given)?);
                number.ok_or("phoneNumber must be E.164")?.into()
            }
            Self::WebhookSecret | Self::OldWebhookSecret => {
                let secret = needed(given)?;
                if !phones::is_webhook_secret(secret) {
                    let message = "must be a valid Standard Webhooks base64 secret";
                    return Err(format!("{name} {message}"));
                }
                secret.into()
            }
            Self::Markets => phones::markets(items(given)?.into_iter())?.into(),
            Self::Recipients => phones::recipients(items(given)?.into_iter())?.into(),
            Self::Place => {
                let place = text(given)?;
                if Url::parse(place).is_err() {
                    return Err("Invalid URL".into());
                }
                let place = place.replace(['\t', '\n', '\r'], "");
                if !place.starts_with("https://") {
                    return Err("baseUrl must use https://".into());
                }
                place.into()
            }
        }))
    }
}

impl Config {
    /// Reads what is needed out of what was given. An app never asked for is refused as well.
    pub fn read(provider: &str, given: &Object) -> Result<Self, String> {
        let form = FORMS.iter().find(|(known, _)| *known == provider);
        let (provider, fields) = form.ok_or("Unknown messaging provider")?;
        let given = |name: &str| given.get(name).unwrap_or(&Value::Undefined);
        if given("provider").as_str() != Some(*provider) {
            return Err("Invalid input".into());
        }
        let enabled = match given("enabled") {
            Value::Undefined => true,
            Value::Bool(enabled) => *enabled,
            _ => return Err("Invalid input: expected boolean".into()),
        };
        let mut values = Vec::new();
        for (name, field) in *fields {
            if let Some(value) = field.read(given(name), name)? {
                values.push((*name, value));
            }
        }
        Ok(Self {
            provider,
            enabled,
            values,
        })
    }

    pub fn value(&self, name: &str) -> Option<&Value> {
        let value = self.values.iter().find(|(known, _)| *known == name);
        value.map(|(_, value)| value)
    }

    pub fn object(&self) -> Object {
        let mut object = Object::new();
        object.insert("provider", self.provider);
        object.insert("enabled", self.enabled);
        for (name, value) in &self.values {
            object.insert(*name, value.clone());
        }
        object
    }

    /// Where people write to the bots, where the app was told.
    pub fn address(&self) -> Option<&str> {
        let is_line = matches!(self.provider, "sendblue" | LINQ | LINQ_WHATSAPP);
        self.value("phoneNumber")
            .filter(|_| is_line)
            .and_then(Value::as_str)
    }
}

/// An app's name and fields, with the choices that were saved.
pub fn described(provider: &str, saved: Option<&Config>) -> Object {
    let described = DESCRIBED
        .iter()
        .find(|described| described.get("provider").and_then(Json::as_str) == Some(provider));
    let part = |name: &str| described.and_then(|described| described.get(name)).cloned();
    let label = part("label").map_or_else(|| provider.into(), Value::from);
    let mut fields = Vec::new();
    let known = part("fields").unwrap_or_default();
    for mut field in known.as_array().cloned().unwrap_or_default() {
        let name = field.get("key").and_then(Json::as_str).unwrap_or_default();
        let choice = saved
            .filter(|_| field.get("options").is_some())
            .and_then(|saved| saved.value(name))
            .and_then(|value| match value {
                Value::Bool(true) => Some("on"),
                Value::Bool(false) => Some("off"),
                value => value.as_str(),
            });
        if let Some((choice, field)) = choice.zip(field.as_object_mut()) {
            field.insert("defaultValue".into(), choice.into());
        }
        fields.push(Value::from(field));
    }
    Object::from_iter([("label", label), ("fields", fields.into())])
}
