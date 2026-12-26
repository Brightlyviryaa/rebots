//! Does what `parity/skills.mjs` asks, a line at a time, so that it can compare the answers with
//! those of the TypeScript code.

#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;
use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::skills::{
    Skill, SkillFile, expand, forced_name, mentioned, named, rename, rename_routine, write,
};
use serde_json::{Value, json};

fn answer(asked: &Value) -> Value {
    let text = |name: &str| asked.get(name).and_then(Value::as_str).unwrap_or_default();
    let pairs: Vec<(String, String)> = asked.get("pairs").map_or_else(Vec::new, |pairs| {
        serde_json::from_value(pairs.clone()).unwrap()
    });
    match text("do") {
        "read" => match SkillFile::read(text("text")) {
            Err(wrong) => json!({ "error": wrong }),
            Ok(file) => {
                let written = write(
                    &file.name,
                    &file.description,
                    &file.body,
                    Some(&file.fields),
                );
                json!([
                    file.name,
                    file.description,
                    file.body,
                    written.map_err(|wrong| wrong.to_string())
                ])
            }
        },
        "mentioned" => json!(mentioned(
            text("text"),
            pairs.iter().map(|(name, _)| name.as_str())
        )),
        "rename" => json!(rename(text("text"), &pairs)),
        "rename_routine" => json!(rename_routine(text("text"), &pairs)),
        "forced" => json!(forced_name(text("text"))),
        "named" => {
            let found = named(text("text"), pairs.iter().map(|(name, _)| name.as_str()));
            let found = found.into_iter().map(str::to_lowercase);
            // In JavaScript's order, which goes by UTF-16 units.
            let found = found.map(|name| (name.encode_utf16().collect::<Vec<_>>(), name));
            let found: BTreeMap<_, _> = found.collect();
            json!(found.values().collect::<Vec<_>>())
        }
        _ => {
            let skills = pairs.iter().map(|(name, content)| Skill { name, content });
            json!(expand(text("text"), &skills.collect::<Vec<_>>()))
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
