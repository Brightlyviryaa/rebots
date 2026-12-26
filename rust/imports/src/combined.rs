//! The instructions of a bot, from those that were chosen.

use rakazo_core::js::{is_space, trim, trim_end};

use crate::plan::{Instruction, Role, Source};
use crate::text::lines;

/// Those of a Rakazo bot are one text, kept as it is. Others are put together: what the agent is
/// first, then how it works, each below a heading only where there are both.
pub fn instructions(source: Source, items: &[&Instruction]) -> String {
    if matches!(source, Source::Rakazo | Source::Template) {
        return items.iter().map(|item| item.content.as_str()).collect();
    }
    let of = |role: Role| {
        let texts = items.iter().filter(|item| item.role == role);
        let texts = texts.map(|item| without_title(&item.title, &item.content));
        texts
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let (persona, working) = (of(Role::Persona), of(Role::Working));
    if persona.is_empty() || working.is_empty() {
        return persona + &working;
    }
    format!("# Persona\n\n{persona}\n\n# Working instructions\n\n{working}")
}

/// Without a title that only names the file, as the bot has no such file.
fn without_title(file: &str, content: &str) -> String {
    let text = lines(content);
    let text = trim_end(text.trim_matches('\n'));
    if trim(text).is_empty() {
        return String::new();
    }
    let name = file.rsplit('/').next().unwrap_or(file);
    let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
    let title = first
        .strip_prefix('#')
        .filter(|title| title.starts_with(is_space));
    let is_file = |title: &str| title.trim_start_matches(is_space).starts_with(name);
    if name.ends_with(".md") && title.is_some_and(is_file) {
        trim(rest).into()
    } else {
        text.into()
    }
}
