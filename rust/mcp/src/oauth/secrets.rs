//! What of a tool server's credentials must never be shown. Mirrors
//! `packages/adapters/src/mcp/oauth/mcp-oauth-secrets.ts`.

use std::sync::LazyLock;

use rakazo_core::js;
use regex::Regex;
use serde_json::Value;

use super::material::{Fields, Material, object, text};

/// Hiding a text hides it wherever it stands, so a short one under a name that says nothing would
/// spoil what people read.
const SHORTEST: usize = 8;

/// Values that are settings, whatever their name says.
const SETTINGS: [&str; 32] = [
    "production",
    "development",
    "staging",
    "test",
    "testing",
    "oauth",
    "openid",
    "true",
    "false",
    "yes",
    "no",
    "on",
    "off",
    "none",
    "null",
    "debug",
    "info",
    "warn",
    "error",
    "http",
    "https",
    "local",
    "localhost",
    "enabled",
    "disabled",
    "default",
    "auto",
    "manual",
    "read",
    "write",
    "sync",
    "async",
];

/// Headers whose values are credentials even when they are short.
const HEADERS: [&str; 8] = [
    "authorization",
    "proxy_authorization",
    "cookie",
    "set_cookie",
    "x_session",
    "x_api_key",
    "api_key",
    "x_auth_token",
];

/// How names end that say which credential they hold.
const CREDENTIALS: [&str; 13] = [
    "secret",
    "password",
    "credential",
    "access_token",
    "refresh_token",
    "id_token",
    "auth_token",
    "session_token",
    "session_id",
    "session_key",
    "session_secret",
    "api_key",
    "api_token",
];

/// What a value or a file may take from a sign-in.
const FROM_SIGN_IN: [&str; 7] = [
    "access_token",
    "refresh_token",
    "client_id",
    "client_secret",
    "expires_at",
    "scope",
    "token_type",
];

/// `{{oauth.access_token}}` and its like.
static REFERENCE: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    let space = r"[\s\u{feff}&&[^\u{85}]]";
    Regex::new(&format!(r"\{{\{{{space}*oauth\.([^{{}}]*)\}}\}}"))
});

/// What a text takes from the sign-in, and what it wants that no sign-in gives.
pub fn references(text: &str) -> (Vec<&'static str>, Vec<String>) {
    let (mut known, mut unknown) = (Vec::new(), Vec::new());
    let found = REFERENCE.as_ref().ok();
    let found = found.into_iter().flat_map(|it| it.captures_iter(text));
    for name in found.filter_map(|it| it.get(1)) {
        let name = js::trim(name.as_str());
        match FROM_SIGN_IN.into_iter().find(|own| *own == name) {
            Some(own) if !known.contains(&own) => known.push(own),
            None if !unknown.iter().any(|it| it == name) => unknown.push(name.to_owned()),
            _ => {}
        }
    }
    (known, unknown)
}

pub fn bearer(secret: &str) -> String {
    if secret.starts_with("Bearer ") {
        secret.to_owned()
    } else {
        format!("Bearer {secret}")
    }
}

/// The headers that every request to the tool server carries.
pub fn headers(material: &Material) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = Vec::new();
    for (name, value) in texts(&material.fields, "headers") {
        headers.push((name.to_owned(), value.to_owned()));
    }
    if let Some(secret) = text(&material.fields, "secret") {
        headers.push(("Authorization".into(), bearer(secret)));
    }
    headers
}

fn normal(name: &str) -> String {
    name.to_lowercase().replace('-', "_")
}

/// Whether a name is one of these, alone or after an underscore.
fn ends_with(name: &str, ends: &[&str]) -> bool {
    ends.iter().any(|end| {
        let start = name.strip_suffix(end);
        start.is_some_and(|start| start.is_empty() || start.ends_with('_'))
    })
}

fn is_header(name: &str) -> bool {
    HEADERS.contains(&normal(name).as_str())
}

fn is_credential(name: &str) -> bool {
    is_header(name) || ends_with(&normal(name), &CREDENTIALS)
}

fn is_number(text: &str) -> bool {
    let is_digits = |text: &str| !text.is_empty() && text.bytes().all(|it| it.is_ascii_digit());
    match text.split_once('.') {
        Some((whole, part)) => is_digits(whole) && is_digits(part),
        None => is_digits(text),
    }
}

/// Whether a value under such a name can be a credential, and is no plain setting.
pub fn looks_secret(value: &str, may_be_number: bool) -> bool {
    let value = js::trim(value);
    !value.is_empty()
        && !SETTINGS.contains(&value.to_lowercase().as_str())
        && (may_be_number || !is_number(value))
}

/// People may put a credential under any name, so only what is short or a plain setting stays.
fn is_secret(name: &str, value: &str) -> bool {
    if is_credential(name) {
        return looks_secret(value, true);
    }
    looks_secret(value, false)
        && (ends_with(&normal(name), &["token"]) || js::length(js::trim(value)) >= SHORTEST)
}

/// The texts, each once, and what stands behind the kind of a header's credential.
#[derive(Default)]
struct Found(Vec<String>);

impl Found {
    fn add_one(&mut self, value: &str) {
        if !self.0.iter().any(|known| known == value) {
            self.0.push(value.to_owned());
        }
    }

    fn add(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        self.add_one(value);
        let kind = ["bearer", "basic"].into_iter().find_map(|kind| {
            let start = value.get(..kind.len())?;
            let rest = value.get(kind.len()..)?;
            start.eq_ignore_ascii_case(kind).then_some(rest)
        });
        let own = kind.map(|rest| (rest, rest.trim_start_matches(js::is_space)));
        if let Some((rest, own)) = own
            && rest.len() > own.len()
            && !own.is_empty()
            && !own.contains(['\n', '\r', '\u{2028}', '\u{2029}'])
        {
            self.add_one(own);
        }
    }
}

fn texts<'a>(of: &'a Fields, name: &str) -> impl Iterator<Item = (&'a str, &'a str)> {
    let entries = object(of, name).into_iter().flatten();
    entries.filter_map(|(name, value)| Some((name.as_str(), value.as_str()?)))
}

/// Everything in it that must not reach a model, a person or a log.
pub fn of(material: &Material) -> Vec<String> {
    let mut found = Found::default();
    let fields = &material.fields;
    let of = |of: Option<&Fields>, name: &str| {
        let value = of.and_then(|of| of.get(name)).and_then(Value::as_str);
        value.unwrap_or_default().to_owned()
    };
    found.add(&of(Some(fields), "secret"));
    found.add(&of(material.tokens(), "access_token"));
    found.add(&of(material.tokens(), "refresh_token"));
    found.add(&of(material.client(), "client_secret"));
    found.add(&of(material.registered(), "client_secret"));
    for (name, value) in texts(fields, "headers") {
        let lower = name.to_lowercase();
        let start = lower.strip_suffix("key");
        let is_key = start.is_some_and(|start| start.is_empty() || start.ends_with(['-', '_']));
        if is_header(name) || is_key || is_secret(name, value) {
            found.add(js::trim(value));
        }
    }
    for (name, value) in texts(fields, "env") {
        if is_secret(name, value) {
            found.add(value);
        }
    }
    // A file that takes its values from the sign-in holds none of its own.
    for (_, file) in texts(fields, "files") {
        if references(file).0.is_empty() && looks_secret(file, false) {
            found.add(file);
        }
    }
    found.0
}
