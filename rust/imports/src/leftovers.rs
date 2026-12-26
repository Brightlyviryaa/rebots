//! What an import could not set up, as the messages that tell it in the chat of the new bot.
//! Nothing runs on them until someone writes there.

use rakazo_core::js::{length, trim};

use crate::LONGEST_MESSAGE;

const OPENING: &str = "The import could not set these up:";
const CLOSING: &str = "Tell me which ones to set up.";
const JOINT: &str = "\n\n";

/// As many messages as their length asks for, each leftover whole. An item is its title and what
/// it says.
pub fn messages<'a>(leftovers: impl IntoIterator<Item = (&'a str, &'a str)>) -> Vec<String> {
    let room = LONGEST_MESSAGE - CLOSING.len() - 2 * JOINT.len();
    let mut messages = Vec::new();
    let mut parts = vec![OPENING.to_owned()];
    let mut size = OPENING.len();
    for (title, content) in leftovers {
        let part = format!("## {}{JOINT}{}", escaped(title), quoted(trim(content)));
        let length = length(&part);
        let is_new = parts.len() <= usize::from(messages.is_empty());
        if size + length > room && !is_new {
            messages.push(parts.join(JOINT));
            parts.clear();
            size = 0;
        }
        parts.push(part);
        size += length + JOINT.len();
    }
    parts.push(CLOSING.into());
    messages.push(parts.join(JOINT));
    messages
}

/// The title stands outside of the quoted text, so nothing in it may be a mark there.
fn escaped(title: &str) -> String {
    let mut text = String::with_capacity(title.len());
    for letter in title.chars() {
        if r"\`*_{}[]()<>#+!|~".contains(letter) {
            text.push('\\');
        }
        text.push(letter);
    }
    text
}

/// The text in a block of code, whose fence is longer than any in it.
fn quoted(text: &str) -> String {
    let runs = text.split(|letter| letter != '`').map(str::len);
    let fence = "`".repeat(runs.max().unwrap_or_default().max(2) + 1);
    format!("{fence}\n{text}\n{fence}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leftover_cannot_end_the_block_it_is_quoted_in() {
        let [message] = messages([("A `b`", "x\n````\ny")]).try_into().unwrap();
        let expected = "The import could not set these up:\n\n## A \\`b\\`\n\n`````\nx\n````\ny\n`````\n\nTell me which ones to set up.";
        assert_eq!(message, expected);
    }

    #[test]
    fn leftovers_that_do_not_fit_get_messages_of_their_own() {
        let long = "x".repeat(60_000);
        let all = messages([("A", long.as_str()), ("B", &long)]);
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|message| message.len() <= LONGEST_MESSAGE));
    }
}
