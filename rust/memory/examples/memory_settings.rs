//! Answers what `parity/settings.mjs` asks, one question a line: what each service makes of
//! settings before anything is sent.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::failure::Failure;
use rakazo_memory::{Provider, Values};
use serde_json::{Value, from_str, json};

fn told<T: Into<Value>>(result: Result<T, Failure>) -> Value {
    match result {
        Ok(value) => value.into(),
        Err(failure) => json!({ "refused": failure.message }),
    }
}

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let (id, settings, text): (String, Values, String) = from_str(&line.unwrap()).unwrap();
        let provider = Provider::find(&id).unwrap();
        let answer = json!({
            "check": told(provider.check(&settings).map(|()| true)),
            "label": provider.label(&settings),
            "target": told(provider.target(&settings)),
            "private": provider.needs_operator(&settings),
            "kept": provider.kept(&settings),
            "unnamed": provider.unnamed_credentials(&text),
        });
        writeln!(out, "{answer}").unwrap();
    }
}
