//! Names the site of one address a line, so that `parity/sites.mjs` can compare the answers with
//! TypeScript's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::sites::url_site;

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let address: String = serde_json::from_str(&line.unwrap()).unwrap();
        writeln!(out, "{}", serde_json::json!(url_site(&address))).unwrap();
    }
}
