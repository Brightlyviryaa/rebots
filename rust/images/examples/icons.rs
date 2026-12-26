//! Makes PNGs of the icons that `parity/icons.mjs` has, one a line, so that it can compare them
//! with TypeScript's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rakazo_images::icon::png;

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let icon = png(&STANDARD.decode(line.unwrap()).unwrap());
        let icon = icon.unwrap_or_default().map(|icon| STANDARD.encode(icon));
        writeln!(out, "{}", icon.unwrap_or_default()).unwrap();
    }
}
