//! Hides the credentials in one message a line, so that `parity/connection_errors.mjs` can compare
//! the answers with TypeScript's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::connection_errors::{Given, sanitize};

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let (message, known): (String, Vec<String>) = serde_json::from_str(&line.unwrap()).unwrap();
        let known: Vec<&str> = known.iter().map(String::as_str).collect();
        let shown = sanitize(&message, &known);
        let gives = Given::new(&known).is_in(&message);
        writeln!(out, "{}", serde_json::json!([shown, gives])).unwrap();
    }
}
