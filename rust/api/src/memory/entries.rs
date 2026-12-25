//! Memory entries: lines with the date they were saved and, for some, the date that ends them.
//! Mirrors `packages/adapters/src/memory/memory-expiry.ts` and the adding half of `memory-tools.ts`.

use std::borrow::Cow;

use rakazo_core::dates::is_day;
use rakazo_core::js::{is_space, trim, trim_end};

use super::MemoryBudget;

struct Stamp<'a> {
    /// Where in the entry it starts.
    at: usize,
    ends: Option<&'a str>,
}

fn has_date_shape(text: &str) -> bool {
    let shape = |(at, byte): (usize, u8)| match at {
        4 | 7 => byte == b'-',
        _ => byte.is_ascii_digit(),
    };
    text.len() == 10 && text.bytes().enumerate().all(shape)
}

/// Reads the `(saved 2026-01-31, ends 2026-02-28)` an entry closes with.
fn stamp(entry: &str) -> Option<Stamp<'_>> {
    const OPENING: &str = "(saved ";
    let inside = entry.strip_suffix(')')?;
    inside.match_indices(OPENING).find_map(|(at, _)| {
        let rest = inside.get(at + OPENING.len()..)?;
        let (saved, rest) = rest.split_at_checked(10)?;
        let ends = match rest {
            "" => None,
            _ => Some(rest.strip_prefix(", ends ")?),
        };
        let broken =
            |text: &str| text.is_empty() || text.contains(['\n', '\r', '\u{2028}', '\u{2029}']);
        (has_date_shape(saved) && !ends.is_some_and(broken)).then_some(Stamp { at, ends })
    })
}

pub fn without_stamp(entry: &str) -> &str {
    match stamp(entry) {
        Some(stamp) => trim_end(entry.get(..stamp.at).unwrap_or_default()),
        None => entry,
    }
}

/// The fact and its end without the saved date, so saving it again another day is a repeat.
fn without_saved_date(entry: &str) -> Cow<'_, str> {
    match stamp(entry) {
        Some(Stamp {
            ends: Some(ends), ..
        }) => format!("{} (ends {ends})", without_stamp(entry)).into(),
        Some(_) => without_stamp(entry).into(),
        None => entry.into(),
    }
}

fn unix_lines(text: &str) -> Cow<'_, str> {
    if text.contains("\r\n") {
        text.replace("\r\n", "\n").into()
    } else {
        text.into()
    }
}

/// Memory without the entries whose end date is before `today`.
pub fn current<'a>(content: &'a str, today: &str) -> Cow<'a, str> {
    let ended = |line: &str| {
        let ends = stamp(trim_end(line)).and_then(|stamp| stamp.ends);
        ends.is_some_and(|ends| has_date_shape(ends) && is_day(ends) && ends < today)
    };
    let lines = unix_lines(content);
    if !lines.split('\n').any(ended) {
        return content.into();
    }
    let kept: Vec<_> = lines.split('\n').filter(|line| !ended(line)).collect();
    kept.join("\n").into()
}

/// Memory with one more entry saved `today`, the same memory when it already holds the fact, or
/// nothing when it has no room.
pub fn add(existing: &str, fact: &str, today: &str, budget: &MemoryBudget) -> Option<String> {
    let entry = format!("{} (saved {today})", without_stamp(trim(fact)));
    // A model copies memory as a prompt shows it, which is escaped.
    let entry = entry
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let entry = unix_lines(trim(&entry)).into_owned();
    let several = entry.contains('\n');
    let comparable = |text: &str| {
        let text = unix_lines(text);
        let lines = text.split('\n');
        let lines = lines.map(|line| without_saved_date(if several { line } else { trim(line) }));
        format!("\n{}\n", lines.collect::<Vec<_>>().join("\n"))
    };
    if comparable(existing.trim_end_matches(is_space)).contains(&comparable(&entry)) {
        return Some(existing.to_owned());
    }
    let gap = if existing.is_empty() || existing.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    let content = format!("{existing}{gap}{entry}\n");
    let size = budget.measure(&content);
    (size <= budget.limit || size <= budget.measure(existing)).then_some(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_whole_stamps() {
        assert_eq!(without_stamp("Likes tea  (saved 2026-01-02)"), "Likes tea");
        assert_eq!(
            without_stamp("(saved x (saved 2026-01-02, ends when )done)"),
            "(saved x"
        );
        for whole in [
            "a (saved 2026-1-02)",
            "a (saved 2026-01-02) ",
            "a (saved 2026-01-02, ends )",
        ] {
            assert_eq!(without_stamp(whole), whole);
        }
    }

    #[test]
    fn drops_entries_that_ended() {
        let memory = "one (saved 2026-01-01, ends 2026-01-31)\r\ntwo (saved 2026-01-01, ends 2026-02-30)\nthree";
        assert_eq!(current(memory, "2026-01-31"), memory);
        let kept = "two (saved 2026-01-01, ends 2026-02-30)\nthree";
        assert_eq!(current(memory, "2026-02-01"), kept);
    }

    #[test]
    fn adds_a_fact_once_while_there_is_room() {
        let budget = MemoryBudget::new(None);
        let once = add("# Bot", "Tea &amp; milk", "2026-01-01", &budget).unwrap();
        assert_eq!(once, "# Bot\nTea & milk (saved 2026-01-01)\n");
        assert_eq!(
            add(&once, "Tea & milk", "2026-02-01", &budget).unwrap(),
            once
        );
        let full = "é".repeat(15_990);
        assert_eq!(add(&full, "More", "2026-01-01", &budget), None);
    }
}
