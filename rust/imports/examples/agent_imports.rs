//! Answers what `parity/agents.mjs` asks, one question a line: what an import of these files offers.
//! The first line says which model providers there are.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::collections::HashMap;
use std::io::{BufRead, Write, stdin, stdout};

use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_imports::combined;
use rakazo_imports::selection::Selection;
use rakazo_imports::settings::{Providers, Settings};
use rakazo_imports::{Available, Files, Siblings, Trigger, read};
use serde::Deserialize;
use serde_json::{Value as Json, from_str, json};

#[derive(Deserialize)]
struct Provider {
    name: String,
    models: Vec<String>,
    addresses: Vec<String>,
}

#[derive(Deserialize)]
struct Catalog(HashMap<String, Provider>);

impl Providers for Catalog {
    fn name(&self, provider: &str) -> Option<String> {
        Some(self.0.get(provider)?.name.clone())
    }

    fn has_model(&self, provider: &str, model: &str) -> bool {
        self.0
            .get(provider)
            .is_some_and(|it| it.models.iter().any(|id| id == model))
    }

    fn is_at(&self, provider: &str, address: &str) -> bool {
        let address = address.trim_end_matches('/');
        self.0
            .get(provider)
            .is_some_and(|it| it.addresses.iter().any(|one| one == address))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Question {
    files: Vec<(String, String)>,
    siblings: Vec<(String, Vec<String>)>,
    apps: Vec<(String, String)>,
    email: bool,
    with_keys: bool,
    may_run: bool,
    notes: Vec<String>,
    skills: Vec<String>,
}

fn shown(settings: &Settings) -> Json {
    let model = settings.model.as_ref().map(|model| {
        json!({
            "title": model.title,
            "provider": model.provider,
            "providerName": model.provider_name,
            "modelId": model.model,
            "known": model.is_known,
        })
    });
    let servers = settings.servers.iter().map(|server| {
        json!({
            "id": server.id,
            "title": server.title,
            "content": server.content,
            "config": Json::from(server.config.clone()),
            "status": format!("{:?}", server.status),
            "warnings": format!("{:?}", server.warnings),
        })
    });
    let routines = settings.routines.iter().map(|routine| {
        let trigger = match &routine.trigger {
            Trigger::Schedule(crons) => json!({ "crons": crons }),
            Trigger::Webhook => json!({ "crons": [], "webhookEnabled": true }),
            Trigger::Git => json!({ "crons": [], "githubEnabled": true }),
            Trigger::Message(app) => json!({ "crons": [], "messageProvider": app }),
            Trigger::Email => json!({ "crons": [], "emailSenders": "owner" }),
        };
        json!({
            "id": routine.id,
            "name": routine.name,
            "prompt": routine.prompt,
            "trigger": trigger,
            "timezone": routine.zone,
            "warnings": format!("{:?}", routine.warnings),
        })
    });
    let keys = settings.keys.iter().map(|key| {
        json!({
            "id": key.id,
            "provider": key.provider,
            "title": key.title,
            "source": key.source,
        })
    });
    let skipped = settings
        .skipped
        .iter()
        .map(|it| json!([it.path, format!("{:?}", it.reason)]));
    json!({
        "model": model,
        "mcpServers": servers.collect::<Vec<_>>(),
        "routines": routines.collect::<Vec<_>>(),
        "apiKeys": keys.collect::<Vec<_>>(),
        "skipped": skipped.collect::<Vec<_>>(),
        "color": settings.color,
        "avatarSet": settings.avatar_set,
    })
}

fn main() {
    let contract = Contract::load().unwrap();
    let mut lines = stdin().lock().lines();
    let catalog: Catalog = from_str(&lines.next().unwrap().unwrap()).unwrap();
    let mut out = stdout().lock();
    for line in lines {
        let asked: Question = from_str(&line.unwrap()).unwrap();
        let files: Files = asked.files.into_iter().collect();
        let siblings: Siblings = asked.siblings.into_iter().collect();
        let available = Available {
            apps: asked.apps,
            email: asked.email,
        };
        let found = read(&contract, &files, &siblings, &available, asked.with_keys);
        let answer = found.map(|mut found| {
            let may_run = asked.may_run;
            let settings = found.settings(&contract, &available, &catalog, &|_| may_run);
            let before = found.plan.value();
            let notes = asked.notes.iter().map(String::as_str);
            found
                .plan
                .rename(notes, asked.skills.iter().map(String::as_str));
            let usual = Selection::usual(&found.plan, &[]);
            let answer = Object::from_iter([
                ("plan", before),
                ("renamed", found.plan.value()),
                (
                    "usual",
                    Value::from(json!([usual.instructions, usual.memory, usual.skills])),
                ),
            ]);
            let settings = settings.as_ref().map(shown);
            let all: Vec<_> = found.plan.instructions.iter().collect();
            let instructions = combined::instructions(found.plan.source, &all);
            json!([Json::from(Value::from(answer)), settings, instructions])
        });
        writeln!(out, "{}", answer.unwrap_or_default()).unwrap();
    }
}
