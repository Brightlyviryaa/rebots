//! Does what `parity/plugins.mjs` asks, a line at a time, so that it can compare the answers with
//! those of the TypeScript code. What GitHub answers comes with each question.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::collections::BTreeSet;
use std::io::{BufRead, Write, stdin, stdout};
use std::sync::{Arc, Mutex};

use rakazo_api::plugins::catalog::{Entry, Query};
use rakazo_api::plugins::github::{Read, fetch};
use rakazo_api::plugins::marketplace::{Reading, Shelf};
use rakazo_api::plugins::parse::parse;
use rakazo_api::plugins::source::Source;
use rakazo_api::plugins::told::{passes, told};
use rakazo_contract::Contract;
use rakazo_core::failure::Failure;
use serde_json::{Map, Value, json};

/// GitHub as the question tells it.
#[derive(Clone)]
struct GitHub {
    answers: Arc<Map<String, Value>>,
    asked: Arc<Mutex<BTreeSet<String>>>,
}

impl Read for GitHub {
    async fn read(&self, address: String, most_bytes: usize) -> Result<String, Failure> {
        let answer = match self.answers.get(&address) {
            Some(Value::String(text)) if text.len() > most_bytes => {
                Err("Response is too large".to_owned())
            }
            Some(Value::String(text)) => Ok(text.clone()),
            Some(wrong) => Err(wrong["failure"].as_str().unwrap().to_owned()),
            None => Err("Request failed: HTTP 404".to_owned()),
        };
        self.asked.lock().unwrap().insert(address);
        answer.map_err(Failure::new)
    }
}

async fn load(contract: &Contract, asked: &Value, github: &GitHub) -> Result<Value, Failure> {
    let text = |name: &str| asked.get(name).and_then(Value::as_str);
    let source = Source::parse(text("source").unwrap()).map_err(Failure::new)?;
    let read = fetch(github, &source, asked["preview"] == true).await?;
    let files: Vec<Value> = read
        .files
        .iter()
        .map(|file| json!([file.path, &*file.content, file.blob]))
        .collect();
    let name = source.folder.as_ref().unwrap_or(&source.git);
    let name = name.rsplit('/').next();
    let plugin = parse(contract, read.files, read.commit, name);
    let plugin = plugin.map_err(|failure| failure.caused_by(Failure::new("parsed")))?;
    let skills = plugin.skills.iter().map(|skill| {
        let files = skill.files.iter();
        let files = files.map(|(path, text)| (path.clone(), json!(&**text)));
        json!([skill.content, Map::from_iter(files)])
    });
    let servers = plugin.servers.iter().map(|server| json!(server.headers));
    Ok(json!({
        "files": files,
        "shown": Value::from(plugin.shown(&[])),
        "format": format!("{:?}", plugin.format),
        "partial": plugin.is_partial(),
        "old": plugin.old_digest,
        "skills": skills.collect::<Vec<_>>(),
        "headers": servers.collect::<Vec<_>>(),
        "address": source.address(None),
    }))
}

async fn browse(contract: &Contract, asked: &Value, github: &GitHub) -> Result<Value, Failure> {
    let at = usize::try_from(asked["registry"].as_u64().unwrap()).unwrap();
    let mut reading = Reading::of(at, Arc::<Shelf>::default(), github.clone()).unwrap();
    let listing = reading.listing(contract).await?;
    let query = Query::new(asked["query"].as_str().unwrap());
    let entries = listing.entries.iter();
    let mut entries: Vec<Entry> = entries.filter_map(|entry| query.found(entry)).collect();
    entries.sort_by(Entry::compare);
    let shown = entries.iter().map(|entry| Value::from(entry.shown()));
    Ok(json!([shown.collect::<Vec<_>>(), listing.skipped]))
}

async fn answer(contract: &Contract, asked: &Value) -> Value {
    let github = GitHub {
        answers: Arc::new(asked["answers"].as_object().cloned().unwrap_or_default()),
        asked: Arc::default(),
    };
    let answer = match asked["do"].as_str() {
        Some("browse") => browse(contract, asked, &github).await,
        _ => load(contract, asked, &github).await,
    };
    let answer = answer.unwrap_or_else(|failure| {
        let told = told(&failure, "otherwise");
        json!({ "failed": failure.message, "told": told, "passes": passes(&failure) })
    });
    let read = github
        .asked
        .lock()
        .unwrap()
        .iter()
        .cloned()
        .collect::<Vec<_>>();
    json!({ "answer": answer, "asked": read })
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let contract = Contract::load().unwrap();
    for line in stdin().lock().lines() {
        let asked: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let answer = answer(&contract, &asked).await;
        let done = json!({ "done": asked["name"], "answer": answer });
        writeln!(stdout().lock(), "{done}").unwrap();
    }
}
