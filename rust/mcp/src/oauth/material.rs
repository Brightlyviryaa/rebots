//! What is kept for a tool server, sealed: its credentials, and how people signed in to it. Mirrors
//! `packages/adapters/src/mcp/oauth/mcp-oauth-material.ts`.

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

use rakazo_core::failure::Failure;
use rakazo_core::js;
use serde_json::{Map, Value, json};
use url::Url;

use super::MISMATCH;
use crate::failure::wrong_address;

pub type Fields = Map<String, Value>;

/// Tokens are renewed this long before they end, for clocks that differ and the time it takes.
const EARLY: f64 = 60_000.0;

/// Fields are read where they are needed, so that those another version wrote stay.
#[derive(Clone, Default, PartialEq)]
pub struct Material {
    pub fields: Fields,
    /// How the server was signed in to.
    pub oauth: Option<Fields>,
}

impl fmt::Debug for Material {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Material")
    }
}

/// Whether JavaScript takes a value for one that is there.
pub fn is_given(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null | Value::Bool(false)) => false,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Number(number)) => number.as_f64() != Some(0.0),
        Some(_) => true,
    }
}

/// A text that says something.
pub fn text<'a>(of: &'a Fields, name: &str) -> Option<&'a str> {
    let text = of.get(name).and_then(Value::as_str);
    text.filter(|text| !text.is_empty())
}

pub fn object<'a>(of: &'a Fields, name: &str) -> Option<&'a Fields> {
    of.get(name).and_then(Value::as_object)
}

pub fn list<'a>(of: &'a Fields, name: &str) -> impl Iterator<Item = &'a str> {
    let list = of.get(name).and_then(Value::as_array);
    list.into_iter().flatten().filter_map(Value::as_str)
}

pub fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    let since = since.unwrap_or_default().as_millis();
    u64::try_from(since).unwrap_or(u64::MAX)
}

/// Tokens, and when they were issued.
#[derive(Clone, Default, PartialEq)]
pub struct Grant {
    pub tokens: Option<Fields>,
    pub obtained_at: Option<Value>,
}

/// Tells one grant from another. Some servers give out new access tokens for the same refresh
/// token, so both count.
pub type GrantKey = Option<String>;

impl Grant {
    pub fn of(oauth: Option<&Fields>) -> Self {
        Self {
            tokens: oauth.and_then(|oauth| object(oauth, "tokens")).cloned(),
            obtained_at: oauth.and_then(|oauth| oauth.get("obtainedAt")).cloned(),
        }
    }

    pub fn key(&self) -> GrantKey {
        let tokens = self.tokens.as_ref()?;
        let part = |name: &str| tokens.get(name).unwrap_or(&Value::Null);
        Some(js::json_text(&json!([
            part("refresh_token"),
            part("access_token")
        ])))
    }

    /// Puts it in place of the grant that is kept there.
    pub fn apply(self, oauth: &mut Fields) {
        let Self {
            tokens,
            obtained_at,
        } = self;
        for (name, value) in [
            ("tokens", tokens.map(Value::Object)),
            ("obtainedAt", obtained_at.filter(|at| is_given(Some(at)))),
        ] {
            match value {
                Some(value) => oauth.insert(name.into(), value),
                None => oauth.shift_remove(name),
            };
        }
    }
}

/// When the access token ends, if its server said so.
pub fn expires_at(oauth: &Fields) -> Option<f64> {
    let lasts = match object(oauth, "tokens")?.get("expires_in")? {
        Value::String(text) => js::finite_number(text)?,
        lasts => lasts.as_f64()?,
    };
    Some(oauth.get("obtainedAt")?.as_f64()? + lasts * 1000.0)
}

/// Whether the access token ends about now and another can be had for it.
pub fn is_over(oauth: &Fields) -> bool {
    let tokens = object(oauth, "tokens");
    let renews = tokens.is_some_and(|tokens| is_given(tokens.get("refresh_token")));
    let end = expires_at(oauth);
    #[allow(clippy::cast_precision_loss)]
    let now = now() as f64;
    renews && end.is_some_and(|end| now >= end - EARLY)
}

/// Whether two are the same client. One may not know its authorization server yet.
pub fn is_same_client(one: Option<&Fields>, other: Option<&Fields>) -> bool {
    let is_same = |name: &str| {
        let part = |client: Option<&Fields>| client.and_then(|client| client.get(name)).cloned();
        part(one) == part(other)
    };
    let server = |client: Option<&Fields>| {
        is_given(client.and_then(|client| client.get("authorization_server")))
    };
    let parts = [
        "client_id",
        "client_secret",
        "scope",
        "authorization_params",
    ];
    parts.into_iter().all(is_same)
        && (!server(one) || !server(other) || is_same("authorization_server"))
}

/// How a sign-in changes what is kept.
#[derive(Clone, Copy, Default)]
pub struct Merge<'a> {
    /// The grant the sign-in last saw. It stays when it was changed since. New tokens replace any.
    pub seen: Option<&'a GrantKey>,
    /// Whether tokens may come back where another process found the old ones ended.
    pub over_none: bool,
    /// Whether whoever signs in at this moment is stopped.
    pub ends_others: bool,
}

/// What is kept after a sign-in changed it.
pub struct Merged {
    pub material: Material,
    /// The grant that stayed in place of the sign-in's.
    pub kept: Option<Grant>,
}

impl Material {
    /// Reads what was sealed. What cannot be read holds nothing.
    pub fn read(text: &str) -> Self {
        let Ok(Value::Object(mut fields)) = js::parse_json(text) else {
            return Self::default();
        };
        let oauth = match fields.shift_remove("oauth") {
            Some(Value::Object(oauth)) => Some(oauth),
            _ => None,
        };
        Self { fields, oauth }
    }

    pub fn written(&self) -> String {
        let mut fields = self.fields.clone();
        fields.extend(
            self.oauth
                .clone()
                .map(|oauth| ("oauth".into(), oauth.into())),
        );
        js::json_text(&fields)
    }

    /// The client that the person registered beforehand.
    pub fn client(&self) -> Option<&Fields> {
        object(&self.fields, "oauthClient")
    }

    fn part(&self, name: &str) -> Option<&Fields> {
        object(self.oauth.as_ref()?, name)
    }

    pub fn tokens(&self) -> Option<&Fields> {
        self.part("tokens")
    }

    pub fn discovery(&self) -> Option<&Fields> {
        self.part("discoveryState")
    }

    /// The client that the server registered for this sign-in.
    pub fn registered(&self) -> Option<&Fields> {
        self.part("clientInformation")
    }

    /// The authorization server that was found or given.
    pub fn issuer(&self) -> Option<&str> {
        text(self.discovery()?, "authorizationServerUrl")
    }

    /// How often sign-ins were ended here. One that began before the last time changes nothing.
    pub fn generation(&self) -> u64 {
        let generation = self.fields.get("oauthGeneration");
        generation.and_then(Value::as_u64).unwrap_or(0)
    }

    pub fn set_generation(&mut self, generation: u64) {
        match generation {
            0 => self.fields.shift_remove("oauthGeneration"),
            _ => {
                let name = "oauthGeneration".to_owned();
                self.fields.insert(name, generation.into())
            }
        };
    }

    /// Whether it holds anything but the count of ended sign-ins.
    pub fn holds_credential(&self) -> bool {
        let holds = |name: &str| match self.fields.get(name) {
            Some(Value::Object(entries)) => !entries.is_empty(),
            Some(Value::Array(entries)) => !entries.is_empty(),
            _ => false,
        };
        is_given(self.fields.get("secret"))
            || ["args", "env", "files", "headers"].into_iter().any(holds)
            || is_given(self.fields.get("oauthClient"))
            || self.oauth.is_some()
    }

    /// The authorization server that the client goes to in a sign-in.
    fn target(&self) -> Result<Option<String>, Failure> {
        let bound = self
            .client()
            .and_then(|client| text(client, "authorization_server"));
        match (bound, self.issuer()) {
            (Some(bound), _) => Ok(Some(bound.to_owned())),
            (None, Some(found)) => {
                let found = Url::parse(found).map_err(|_| wrong_address())?;
                Ok(Some(found.into()))
            }
            (None, None) => Ok(None),
        }
    }

    /// What to keep of `self`, which is kept now, and `new`, which a sign-in holds.
    pub fn merged(mut self, new: &Self, how: Merge<'_>) -> Result<Merged, Failure> {
        let mut kept = None;
        let generation = self.generation();
        if let Some(oauth) = &new.oauth {
            // What a sign-in holds belongs to its client.
            if !is_same_client(new.client(), self.client()) {
                return Err(super::refused_credential(
                    "MCP OAuth client changed during authorization; reconnect this server",
                ));
            }
            let bound = self
                .client()
                .and_then(|client| text(client, "authorization_server"));
            let bound = bound.map(str::to_owned);
            // Of two sign-ins the first decides where a client that may go anywhere goes.
            if let (Some(bound), Some(target)) = (&bound, new.target()?)
                && *bound != target
            {
                return Err(Failure::named(MISMATCH, super::OTHER_SERVER));
            }
            let is_ended = new.generation() != generation;
            let target = new.client();
            let target = target.and_then(|client| text(client, "authorization_server"));
            if let (false, None, Some(target)) = (is_ended, &bound, target)
                && let Some(Value::Object(client)) = self.fields.get_mut("oauthClient")
            {
                client.insert("authorization_server".into(), target.into());
            }
            let stored = self.oauth.take();
            let mut next = Some(oauth.clone());
            let present = Grant::of(stored.as_ref());
            let was_cleared = how.over_none && stored.is_some() && present.tokens.is_none();
            let is_newer = how.seen.is_some_and(|seen| *seen != present.key());
            if is_ended || (is_newer && !was_cleared) {
                kept = Some(present.clone());
                next = match (stored, next) {
                    // It belongs to a newer sign-in as a whole, its client included.
                    (Some(stored), _) if is_ended => Some(stored),
                    (Some(_), Some(mut next)) => {
                        present.apply(&mut next);
                        Some(next)
                    }
                    _ => None,
                };
            }
            self.oauth = next;
        } else {
            self.oauth = None;
        }
        self.set_generation(if how.ends_others {
            generation + 1
        } else {
            generation.max(new.generation())
        });
        Ok(Merged {
            material: self,
            kept,
        })
    }
}
