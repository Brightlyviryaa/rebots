//! Lays out one Markdown text a line, so that `parity/visible_text.mjs` can compare the answers with
//! TypeScript's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::visible_text::visible_text;

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let text: String = serde_json::from_str(&line.unwrap()).unwrap();
        writeln!(out, "{}", serde_json::json!(visible_text(&text))).unwrap();
    }
}
