//! Skills a member taught by showing them. Mirrors `packages/core/src/skills/teach-playbook.ts`.

use std::sync::LazyLock;

use regress::Regex;
use serde_json::Value;

use super::forced_prompt::MEETING;
use super::playbook_prompt as words;
use crate::js;

/// How to do what the member showed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Playbook {
    pub when_to_use: String,
    pub inputs: Vec<String>,
    pub steps: Vec<String>,
    pub check: String,
    pub returns: String,
    pub approval: String,
    pub failure: String,
}

impl Default for Playbook {
    fn default() -> Self {
        Self {
            when_to_use: words::DEFAULT_WHEN_TO_USE.into(),
            inputs: Vec::new(),
            steps: vec![words::DEFAULT_STEP.into()],
            check: words::DEFAULT_CHECK.into(),
            returns: words::DEFAULT_WHAT_TO_RETURN.into(),
            approval: words::DEFAULT_APPROVAL.into(),
            failure: words::DEFAULT_FAILURE.into(),
        }
    }
}

impl Playbook {
    /// A playbook as it is stored.
    pub fn read(stored: &Value) -> Self {
        if !matches!(stored, Value::Object(_) | Value::Array(_)) {
            return Self::default();
        }
        let text = |name: &str| match stored.get(name) {
            None | Some(Value::Null) => String::new(),
            Some(value) => js::text_of(value),
        };
        let list = |name: &str| match stored.get(name) {
            Some(Value::Array(all)) => all.iter().map(js::text_of).collect(),
            _ => Vec::new(),
        };
        Self {
            when_to_use: text("whenToUse"),
            inputs: list("inputs"),
            steps: list("steps"),
            check: text("howToCheck"),
            returns: text("whatToReturn"),
            approval: text("approvalBoundaries"),
            failure: text("failureHandling"),
        }
    }
}

const VERBS: [&str; 6] = ["run", "use", "do", "repeat", "perform", "execute"];

/// Whether `word` stands in the text by itself. `is_part` tells whether a letter next to it makes
/// it part of a longer word.
fn has_word(text: &str, word: &str, is_part: impl Fn(char) -> bool) -> bool {
    let Some(first) = word.chars().next() else {
        return false;
    };
    let mut from = 0;
    while let Some(at) = text.get(from..).and_then(|rest| rest.find(word)) {
        let start = from + at;
        let before = text.get(..start).and_then(|text| text.chars().next_back());
        let after = text.get(start + word.len()..);
        let after = after.and_then(|text| text.chars().next());
        if ![before, after].into_iter().flatten().any(&is_part) {
            return true;
        }
        from = start + first.len_utf8();
    }
    false
}

fn is_letter_or_number(letter: char) -> bool {
    static PATTERN: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::with_flags(r"[\p{L}\p{N}]", "u").ok());
    let mut text = [0; 4];
    let text = letter.encode_utf8(&mut text);
    PATTERN
        .as_ref()
        .is_some_and(|pattern| pattern.find(text).is_some())
}

/// Whether a prompt asks for a taught skill: it says to do something and has the whole name. A name
/// alone would take over any request with a common word in it.
pub fn invokes(prompt: &str, name: &str) -> bool {
    let (name, text) = (js::trim(name).to_lowercase(), prompt.to_lowercase());
    !prompt.contains(MEETING)
        && js::length(&name) >= 3
        && !text.starts_with("run taught skill:")
        && VERBS.iter().any(|verb| {
            has_word(&text, verb, |letter| {
                letter.is_ascii_alphanumeric() || letter == '_'
            })
        })
        && has_word(&text, &name, is_letter_or_number)
}
