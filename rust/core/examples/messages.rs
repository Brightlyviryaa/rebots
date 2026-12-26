//! Does what `parity/messages.mjs` asks, a line at a time, so that it can compare the answers with
//! those of the TypeScript code.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::messages::attached::{File, prompt};
use rakazo_core::messages::commands::is_stop;
use rakazo_core::messages::credentials::{has_random_token, looks_like_one};
use rakazo_core::messages::links::label;
use rakazo_core::messages::mentions::{Chosen, Named, recipients};
use rakazo_core::messages::quotes::{Quote, Said, quote};
use rakazo_core::messages::redaction::without_credentials;
use serde_json::{Value, json};

fn list(asked: &Value, name: &str) -> Vec<String> {
    let list = asked.get(name).cloned();
    list.map_or_else(Vec::new, |list| serde_json::from_value(list).unwrap())
}

fn answer(asked: &Value) -> Value {
    let text = |name: &str| asked.get(name).and_then(Value::as_str).unwrap_or_default();
    match text("do") {
        "stop" => json!(is_stop(text("text"))),
        "credential" => json!(looks_like_one(text("text"))),
        "token" => json!(has_random_token(text("text"))),
        "redact" => json!(without_credentials(text("text"))),
        "label" => json!(label(text("text"), text("href"))),
        "prompt" => {
            let files = list(asked, "files");
            let files = files.iter().map(|name| File {
                name,
                kind: if name.len() % 2 == 0 {
                    "image/png"
                } else {
                    "text/plain"
                },
                size: 7,
            });
            let files: Vec<_> = files.collect();
            json!(prompt(text("text"), &files, &list(asked, "apps")))
        }
        "quote" => {
            let said = match text("role") {
                "user" => Said::Plain,
                _ => Said::Markdown,
            };
            match quote(&[text("text")], text("hint"), &said) {
                Quote::Found(found) => json!({ "found": found }),
                Quote::Missing => json!("missing"),
                Quote::Formatted => json!("formatted"),
            }
        }
        _ => {
            let (members, people) = (list(asked, "members"), list(asked, "people"));
            let named = |names: &'static str, list: &[String]| {
                let ids = (0..list.len()).map(|at| format!("{names}{at}"));
                ids.collect::<Vec<_>>()
            };
            let (member_ids, people_ids) = (named("m", &members), named("p", &people));
            fn all<'a>(ids: &'a [String], names: &'a [String]) -> Vec<Named<'a>> {
                let all = ids.iter().zip(names);
                all.map(|(id, name)| Named { id, name }).collect()
            }
            let chosen = Chosen {
                bots: &list(asked, "bots"),
                people: &list(asked, "chosen"),
            };
            let found = recipients(
                text("text"),
                &all(&member_ids, &members),
                &all(&people_ids, &people),
                &chosen,
                asked.get("replied").and_then(Value::as_str),
            );
            json!([found.bots, found.people, found.names_nobody])
        }
    }
}

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let asked = serde_json::from_str(&line.unwrap()).unwrap();
        writeln!(out, "{}", answer(&asked)).unwrap();
    }
}
