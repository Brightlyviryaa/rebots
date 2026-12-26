//! Draws the bots that `parity/thumbnails.mjs` asks for small, one a line, so that it can compare
//! them with TypeScript's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_images::avatars::drawing::{Appearance, Look};
use rakazo_images::thumbnail::thumbnails;

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let line: (String, String, Option<String>) = serde_json::from_str(&line.unwrap()).unwrap();
        let (id, color, set) = line;
        let look = Look {
            id: &id,
            color: &color,
            set: set.as_deref(),
        };
        let shown = thumbnails(&look.portrait(Appearance::Light).unwrap());
        let shown = match shown {
            Ok(shown) => serde_json::json!([shown.small, shown.large]),
            Err(failure) => failure.to_string().into(),
        };
        writeln!(out, "{shown}").unwrap();
    }
}
