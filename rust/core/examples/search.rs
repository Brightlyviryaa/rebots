//! Finds what `parity/search.mjs` asks for in a text a line, so that it can compare the answers
//! with TypeScript's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::search::{Wanted, escape_json_wildcards, links};

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let (text, query): (String, String) = serde_json::from_str(&line.unwrap()).unwrap();
        let wanted = Wanted::new(&query);
        let found = (
            links(&text),
            wanted.is_in(&text),
            wanted.snippet(&text),
            escape_json_wildcards(&query),
        );
        writeln!(out, "{}", serde_json::to_string(&found).unwrap()).unwrap();
    }
}
