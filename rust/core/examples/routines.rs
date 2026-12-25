//! Answers one question a line, so that `parity/routines.mjs` can compare the answers with TypeScript's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::js::compare;
use rakazo_core::routines::{Planned, Routine, Runs, occurrences};
use rakazo_core::zones::Zone;
use serde_json::{Value, json};

fn answer(question: &Value) -> Value {
    let text = |key: &str| question[key].as_str().unwrap_or_default();
    let time = |key: &str| question[key].as_i64();
    if question["one"].is_string() {
        return json!(compare(text("one"), text("two")) as i8);
    }
    let from = time("from").unwrap_or_default();
    let crons = question["crons"].as_array().into_iter().flatten();
    let crons = crons.filter_map(Value::as_str).map(str::to_owned);
    if question["moved"].is_string() {
        let (old, new) = (Zone::or_utc(text("zone")), Zone::or_utc(text("moved")));
        let planned = Planned {
            crons: crons.collect(),
            next_run: time("next"),
            ends: time("ends"),
            active: question["active"] == true,
            watches: question["watches"] == true,
        };
        return json!([
            planned.next_run_in(&old, &new, from),
            planned.end_in(&old, &new)
        ]);
    }
    if let Some(to) = time("to") {
        let routine = Routine {
            crons: crons.collect(),
            timezone: text("zone").to_owned(),
            next_run_at: time("next"),
            ends_at: time("ends"),
            created_at: time("created").unwrap_or_default(),
        };
        return json!(occurrences(&routine, from, to));
    }
    let zone = Zone::or_utc(text("zone"));
    match Runs::new(text("cron"), &zone) {
        Err(message) => json!(message),
        Ok(runs) => {
            let mut last = Some(from);
            let next = |_| {
                last = last.and_then(|from| runs.after(from));
                last
            };
            json!((0..6).map(next).collect::<Vec<_>>())
        }
    }
}

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let question = serde_json::from_str(&line.unwrap()).unwrap();
        writeln!(out, "{}", answer(&question)).unwrap();
    }
}
