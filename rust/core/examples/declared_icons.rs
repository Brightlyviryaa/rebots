//! Names the icons that pages declare, one page a line, so that `parity/declared_icons.mjs` can compare the
//! answers with TypeScript's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::web::icons::{declared, origin};
use url::Url;

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let (address, html): (String, Option<String>) =
            serde_json::from_str(&line.unwrap()).unwrap();
        let answer = match html {
            Some(html) => declared(&html, &Url::parse(&address).unwrap()).into(),
            None => serde_json::json!(origin(&address)),
        };
        writeln!(out, "{answer}").unwrap();
    }
}
