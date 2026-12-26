//! What an OAuth server answers when it refuses. Mirrors
//! `packages/adapters/src/mcp/oauth/mcp-oauth-rejection.ts`.

use rakazo_core::js;
use serde_json::Value;

use crate::answer::{Answer, text_of};
use crate::failure::sanitize;

const MOST_CHARACTERS: usize = 8_000;
const MOST_BYTES: usize = MOST_CHARACTERS * 3;

#[derive(Clone, Debug)]
pub struct Rejection {
    pub status: u16,
    pub code: String,
    pub description: String,
}

fn is_code(text: &str) -> bool {
    let is_part = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-');
    (1..=64).contains(&text.len()) && text.bytes().all(is_part)
}

/// Reads a refusal, and leaves the body to be read again.
pub async fn read(answer: &mut Answer) -> Option<Rejection> {
    let text = text_of(&answer.body.look(MOST_BYTES).await?);
    if js::length(&text) > MOST_CHARACTERS {
        return None;
    }
    let Value::Object(body) = js::parse_json(&text).ok()? else {
        return None;
    };
    let text = |name: &str| body.get(name).and_then(Value::as_str);
    Some(Rejection {
        status: answer.status.as_u16(),
        code: text("error").filter(|code| is_code(code))?.into(),
        description: text("error_description").unwrap_or_default().into(),
    })
}

impl Rejection {
    /// Whether the server registers no client like this one, whatever else is tried.
    pub fn registers_none(&self) -> bool {
        let said = js::trim(&self.description).to_ascii_lowercase();
        let said = said.strip_suffix('.').unwrap_or(&said);
        self.code == "invalid_client_metadata"
            && [
                "dynamic registration is not available for this client",
                "dynamic client registration is not available for this client",
            ]
            .contains(&said)
    }

    /// The refusal for people, if it is the one that `said` is about. An earlier one must not
    /// explain a later failure.
    pub fn explains(&self, said: &str, secrets: &[String]) -> Option<String> {
        if said.contains("Raw body:") {
            return None;
        }
        // All of it, because a part of a secret is not recognised.
        let clean = sanitize(&self.description, secrets);
        if js::trim(&clean) != js::trim(said) {
            return None;
        }
        let description = js::one_line(&clean);
        let description = js::prefix(&description, 300);
        let Self { status, code, .. } = self;
        let detail = match description {
            "" => format!("HTTP {status} {code}"),
            _ => format!("HTTP {status} {code}: {description}"),
        };
        Some(sanitize(&detail, secrets))
    }
}
