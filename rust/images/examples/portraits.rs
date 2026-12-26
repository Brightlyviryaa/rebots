//! Draws the bots that `parity/portraits.mjs` asks for, one a line, so that it can compare them
//! with TypeScript's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_images::avatars::drawing::{Appearance, Look, Portrait};

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let line: (String, String, Option<String>, bool) =
            serde_json::from_str(&line.unwrap()).unwrap();
        let (id, color, set, is_dark) = line;
        let look = Look {
            id: &id,
            color: &color,
            set: set.as_deref(),
        };
        let page = if is_dark {
            Appearance::Dark
        } else {
            Appearance::Light
        };
        let shown = match look.portrait(page) {
            Some(Portrait::Picture(picture)) => format!("picture {picture}"),
            Some(Portrait::Drawn(drawn)) => drawn,
            None => "nothing".to_owned(),
        };
        writeln!(out, "{}", serde_json::to_string(&shown).unwrap()).unwrap();
    }
}
