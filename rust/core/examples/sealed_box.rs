//! Seals and opens values with keys TypeScript holds, one request a line, so that
//! `parity/sealed_box.mjs` can check that each side reads what the other wrote.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::sealed_box::{BoxKey, seal};
use serde_json::{Value, json};

fn main() {
    let key = BoxKey::new().unwrap();
    let mut out = stdout().lock();
    writeln!(out, "{}", json!(key.public)).unwrap();
    for line in stdin().lock().lines() {
        let asked: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let text = |name: &str| asked.get(name).and_then(Value::as_str);
        let answer = match (text("seal"), text("open")) {
            (Some(value), _) => seal(text("to").unwrap(), value).ok(),
            (_, Some(sealed)) => key.open(sealed),
            _ => None,
        };
        writeln!(out, "{}", json!(answer)).unwrap();
        out.flush().unwrap();
    }
}
