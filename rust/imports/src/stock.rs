//! Tells files that the source wrote for a new agent from those someone changed.

use std::collections::HashMap;
use std::sync::LazyLock;

use rakazo_core::js;
use serde::Deserialize;

use crate::text::lines;

/// What is known of other assistants, from the tables of the TypeScript source.
#[derive(Default, Deserialize)]
pub struct Tables {
    /// The providers of variables that hold their keys.
    pub keys: HashMap<String, String>,
    /// The names other tools have for providers.
    pub providers: HashMap<String, String>,
    openclaw: HashMap<String, Vec<String>>,
    hermes: Vec<String>,
}

pub static TABLES: LazyLock<Tables> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../generated/assistants.json")).unwrap_or_default()
});

pub fn is_of_openclaw(path: &str, content: &str) -> bool {
    let known = TABLES.openclaw.get(path);
    known.is_some_and(|known| known.contains(&fingerprint(&without_front(content))))
}

pub fn is_of_hermes(content: &str) -> bool {
    TABLES.hermes.contains(&fingerprint(content))
}

fn without_front(content: &str) -> String {
    let text = lines(content.strip_prefix('\u{feff}').unwrap_or(content));
    let rest = text.strip_prefix("---\n").and_then(|rest| {
        let (_, after) = rest.split_once("\n---\n")?;
        Some(after.to_owned())
    });
    rest.unwrap_or(text)
}

/// The FNV-1a hash and the length of the text with one space between its words.
fn fingerprint(content: &str) -> String {
    let text = js::one_line(content);
    let hash = text.bytes().fold(0x811c_9dc5_u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    format!("{hash:x}:{}", text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tables_can_be_read() {
        assert!(!TABLES.keys.is_empty() && !TABLES.openclaw.is_empty());
    }
}
