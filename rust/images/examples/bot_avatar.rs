//! Chooses the avatars that `parity/bot_avatar.mjs` asks for, one a line, so that it can compare
//! them with TypeScript's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_images::avatars::choice::{Asked, organic, seeded};
type Line = (
    Vec<(String, String)>,
    bool,
    (Option<String>, Option<String>, Option<u32>),
    u32,
    u64,
);

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let line: Line = serde_json::from_str(&line.unwrap()).unwrap();
        let (others, is_organic, (id, color, family), mut state, now) = line;
        let mut random = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Ok(f64::from(state) / 4_294_967_296.0)
        };
        let asked = Asked {
            id: id.as_deref(),
            color: color.as_deref(),
            family,
        };
        let avatar = if is_organic {
            organic(&others, &asked, &mut random, now)
        } else {
            seeded(&asked, &mut random, now)
        };
        let avatar = avatar.unwrap();
        writeln!(
            out,
            "{}",
            serde_json::to_string(&(avatar.id, avatar.color)).unwrap()
        )
        .unwrap();
    }
}
