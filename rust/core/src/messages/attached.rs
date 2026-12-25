//! What a bot is told of the files a message brings. Mirrors `promptTextForAttachments` and
//! `buildSendPrompt`.

use crate::attachments::is_image;
use crate::js::{json_text, trim};

pub struct File<'a> {
    pub name: &'a str,
    pub kind: &'a str,
    pub size: i64,
}

const CONNECTORS: &str = "Use these connectors if relevant:";

/// The message with a note of each file that is no picture, and the apps to use.
pub fn prompt(text: &str, files: &[File<'_>], apps: &[String]) -> String {
    let mut parts = vec![trim(text).to_owned()];
    let notes = files.iter().filter(|file| !is_image(file.kind));
    parts.extend(notes.map(|File { name, kind, size }| {
        let name = json_text(name);
        format!("User attached file {name} ({kind}, {size} bytes).")
    }));
    parts.retain(|part| !part.is_empty());
    let prompt = match parts.is_empty() {
        true => "See attached files.".to_owned(),
        false => parts.join("\n\n"),
    };
    if apps.is_empty() {
        return prompt;
    }
    let named = named(&prompt);
    let mut names: Vec<&str> = Vec::new();
    let known = named.map_or("", |(_, names)| names).split(',');
    for name in known.chain(apps.iter().map(String::as_str)).map(trim) {
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    let line = format!("{CONNECTORS} {}.", names.join(", "));
    match named {
        Some((existing, _)) => prompt.replacen(existing, &line, 1),
        None => format!("{prompt}\n\n{line}"),
    }
}

/// The line of a prompt that already names apps, and the names in it.
fn named(prompt: &str) -> Option<(&str, &str)> {
    let mut lines = prompt.split(['\n', '\r', '\u{2028}', '\u{2029}']);
    lines.find_map(|line| {
        let names = line.strip_prefix(CONNECTORS)?.strip_prefix(' ')?;
        Some((line, names.strip_suffix('.')?))
    })
}
