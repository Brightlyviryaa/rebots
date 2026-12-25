//! Sorts one run's failure a line, so that `parity/run_errors.mjs` can compare the answers with
//! TypeScript's.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::runs::errors::{Kind, Recovery, normalize, rate_limit_resets_at, shown};
use serde_json::json;

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let (details, now): (String, i64) = serde_json::from_str(&line.unwrap()).unwrap();
        let error = normalize(&details, now);
        let answer = json!([
            error.summary,
            error.details,
            error.recovery.map(Recovery::name),
            error.retry_may_help,
            error.resets_at,
            error.kind.map(Kind::name),
            error.period,
            error.status,
            error.provider_message,
            shown(Some(&details), now),
            rate_limit_resets_at(&details, now),
        ]);
        writeln!(out, "{answer}").unwrap();
    }
}
