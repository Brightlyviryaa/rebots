//! Answers what `parity/approvals.mjs` asks, one question a line: how instructions changed, or the
//! key of an action.

#![allow(clippy::unwrap_used)]

use std::io::{BufRead, Write, stdin, stdout};

use rakazo_core::approvals::{changes::shown, key::effect_key};
use serde_json::{Value, from_str, json};

fn main() {
    let mut out = stdout().lock();
    for line in stdin().lock().lines() {
        let line: Value = from_str(&line.unwrap()).unwrap();
        let answer = match line.as_array().unwrap().as_slice() {
            [before, after] => shown(before.as_str().unwrap(), after.as_str().unwrap()),
            [run, tool, arguments] => {
                effect_key(run.as_str().unwrap(), tool.as_str().unwrap(), arguments)
            }
            _ => String::new(),
        };
        writeln!(out, "{}", json!(answer)).unwrap();
    }
}
