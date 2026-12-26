//! Cards on which someone connects an app. Mirrors `packages/core/src/integrations/app-connect.ts`
//! and `featured-connectors.ts` beside it.

use rakazo_contract::value::Value;

use crate::threads::blocks::kind;

/// Whose app a card is about that does not say so.
const USUAL: &str = "composio";
/// Whose cards are about tool servers offered by name.
pub const PRESETS: &str = "mcp_preset";

/// Every name of the apps that providers call differently, by its key.
const NAMES: [(&str, &str); 10] = [
    ("gmail", "gmail"),
    ("googlemail", "gmail"),
    ("googlecalendar", "calendar"),
    ("gcal", "calendar"),
    ("googledrive", "drive"),
    ("gdrive", "drive"),
    ("slack", "slack"),
    ("slackbot", "slack"),
    ("notion", "notion"),
    ("notionso", "notion"),
];

/// A name without what people write differently: its letters and digits only.
pub fn key(name: &str) -> String {
    let name = name.to_lowercase();
    let kept = name.chars().filter(char::is_ascii_alphanumeric);
    kept.collect()
}

fn is_same(one: &str, other: &str) -> bool {
    let known = |name: &str| {
        let key = key(name);
        NAMES
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, id)| id)
    };
    one.to_lowercase() == other.to_lowercase()
        || known(one).is_some_and(|app| known(other) == Some(app))
}

/// The card as it is once the app is connected, unless it is another app's or already was.
pub fn connected(block: &Value, connector: Option<&str>, provider: &str) -> Option<Value> {
    let text = |name: &str| block.at(name).as_str();
    let connector = connector.unwrap_or(USUAL);
    let is_open = kind(block) == Some("app_connect")
        && text("connectorId").unwrap_or(USUAL) == connector
        && text("status") != Some("connected")
        && text("provider").is_some_and(|own| is_same(own, provider));
    let mut block = block.as_object().filter(|_| is_open)?.clone();
    block.insert("status", "connected");
    Some(block.into())
}
