//! The passage of a message that a reply quotes. Mirrors `deriveMessageQuote` in
//! `packages/core/src/messages/message-quote.ts`.

use std::ops::Range;

use unicode_normalization::UnicodeNormalization;

use crate::js::{is_space, length, one_line, prefix, trim};
use crate::visible_text::{shown_text, visible_text};

/// More than messages hold. Longer ones cannot be quoted.
const SOURCE: usize = 100_000;
const QUOTE: usize = 2_000;

/// What a message says and how people see it.
pub enum Said {
    /// As a bot writes it.
    Markdown,
    /// As a person writes it.
    Plain,
}

/// Which passage was meant.
#[derive(Debug, PartialEq, Eq)]
pub enum Quote {
    Found(String),
    /// The message does not say this.
    Missing,
    /// The app shows this message in another way than it was written, which is not laid out here.
    Formatted,
}

/// Text with one space between its words, and where each character comes from.
struct Flat {
    text: String,
    /// Where each character starts in `text`, and what it stands for in the source.
    origins: Vec<(usize, Range<usize>)>,
}

impl Flat {
    fn of(source: &str) -> Self {
        let mut flat = Self {
            text: String::with_capacity(source.len()),
            origins: Vec::with_capacity(source.len()),
        };
        let mut space = None;
        for (at, character) in source.char_indices() {
            if is_space(character) {
                space.get_or_insert(at);
                continue;
            }
            if let Some(start) = space.take().filter(|_| !flat.text.is_empty()) {
                flat.origins.push((flat.text.len(), start..at));
                flat.text.push(' ');
            }
            let own = at..at + character.len_utf8();
            flat.origins.push((flat.text.len(), own));
            flat.text.push(character);
        }
        flat
    }

    /// What `part` stands for in the source.
    fn origin(&self, part: &str) -> Option<Range<usize>> {
        let start = self.text.find(part)?;
        let place = |at| self.origins.partition_point(|(own, _)| *own < at);
        let first = self.origins.get(place(start))?;
        let last = self
            .origins
            .get(place(start + part.len()).checked_sub(1)?)?;
        Some(first.1.start..last.1.end)
    }
}

fn cleaned(excerpt: &str) -> String {
    let excerpt = excerpt.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(excerpt.len());
    let mut blank = 0;
    for line in excerpt.split('\n').map(one_line) {
        blank = if line.is_empty() { blank + 1 } else { 0 };
        // An excerpt starts and ends with text, so every blank line is between two others.
        if blank < 2 {
            out.push_str(&line);
            out.push('\n');
        }
    }
    trim(&out).to_owned()
}

/// Whether the app may show other text than the person wrote: formatting, links and addresses.
fn may_be_formatted(text: &str) -> bool {
    let starts = |line: &str| {
        let line = line
            .strip_prefix(['\n', '\r', '\u{2028}', '\u{2029}'])
            .unwrap_or(line);
        matches!(
            line.trim_start_matches(' ').chars().next(),
            Some('#' | '>' | '-' | '+')
        )
    };
    text.contains(['*', '_', '~', '`', '@', '['])
        || text.contains("://")
        || text.to_lowercase().contains("mailto:")
        || text
            .split_inclusive(['\n', '\r', '\u{2028}', '\u{2029}'])
            .any(starts)
}

/// The passage that `hint` selects, as the texts of the message hold it.
pub fn quote(texts: &[&str], hint: &str, said: &Said) -> Quote {
    let hint: String = prefix(trim(hint), QUOTE).nfc().collect();
    let hint = one_line(&hint);
    let mut total = 0;
    for text in texts {
        total += length(text);
    }
    if hint.is_empty() || total > SOURCE {
        return Quote::Missing;
    }
    let passage = |form: &str| {
        let shown: String = form.nfc().collect();
        let found = shown.get(Flat::of(&shown).origin(&hint)?)?;
        Some(prefix(&cleaned(found), QUOTE).to_owned())
    };
    for text in texts {
        let found = match said {
            Said::Plain => passage(text),
            Said::Markdown => passage(&shown_text(text)).or_else(|| passage(&visible_text(text))),
        };
        match found {
            Some(found) => return Quote::Found(found),
            None if matches!(said, Said::Plain) && may_be_formatted(text) => {
                return Quote::Formatted;
            }
            None => {}
        }
    }
    Quote::Missing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quote_is_text_of_its_message() {
        let found = |text: &str, hint| match quote(&[text], hint, &Said::Markdown) {
            Quote::Found(found) => found,
            other => format!("{other:?}"),
        };
        assert_eq!(
            found("Some **bold  words**\nhere", "bold words here"),
            "bold words here"
        );
        assert_eq!(
            found("See https://www.example.com/a/", "example.com/a"),
            "example.com/a"
        );
        assert_eq!(found("Some words", "Other words"), "Missing");
        let plain = quote(&["2 * 3"], "2 · 3", &Said::Plain);
        assert_eq!(plain, Quote::Formatted);
    }
}
