//! Stands in for `git` and `docker` in `parity/compare.mjs`: writes down how it was called, and
//! answers as the scenario's `world.json` says. It works on the folder above the current one.

#![allow(clippy::indexing_slicing)]

use std::fs::OpenOptions;
use std::io::Write;
use std::process::ExitCode;
use std::time::Duration;

use regress::Regex;
use serde_json::{Value, json};

type Failed = Box<dyn std::error::Error>;

fn answer() -> Result<u8, Failed> {
    let mut args = std::env::args();
    let program = args.next().unwrap_or_default();
    let program = program.rsplit('/').next().unwrap_or_default();
    let args: Vec<String> = args.collect();
    let line = format!("{program} {}", args.join(" "));
    let mut env: Vec<_> = std::env::vars().collect();
    env.sort();
    let pinned = if line.starts_with("docker compose") {
        std::fs::read_to_string(".env").unwrap_or_default()
    } else {
        String::new()
    };
    let call = json!({ "line": line, "args": args, "env": env, "pinned": pinned });
    let mut calls = OpenOptions::new()
        .create(true)
        .append(true)
        .open("../calls")?;
    calls.write_all(format!("{call}\n").as_bytes())?;

    let world: Value = serde_json::from_str(&std::fs::read_to_string("../world.json")?)?;
    for (at, rule) in world["rules"].as_array().into_iter().flatten().enumerate() {
        let rule = rule.as_array().ok_or("a rule is a list")?;
        let (pattern, answers) = rule.split_first().ok_or("a rule has a pattern")?;
        if Regex::new(pattern.as_str().unwrap_or_default())?
            .find(&line)
            .is_none()
        {
            continue;
        }
        // The answers in turn, and then the last one again.
        let mut turns = (1..answers.len()).filter(|turn| {
            let mark = format!("../turn-{at}-{turn}");
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(mark)
                .is_ok()
        });
        let turn = turns.next().unwrap_or(answers.len());
        let given = answers.get(turn - 1).unwrap_or(&Value::Null);
        std::thread::sleep(Duration::from_millis(given["wait"].as_u64().unwrap_or(0)));
        if let Some(file) = given["remove"].as_str() {
            std::fs::remove_file(file)?;
        }
        let out = given.as_str().or_else(|| given["out"].as_str());
        print!("{}", out.unwrap_or_default());
        eprint!("{}", given["err"].as_str().unwrap_or_default());
        return Ok(u8::try_from(given["code"].as_u64().unwrap_or(0))?);
    }
    Ok(0)
}

fn main() -> ExitCode {
    match answer() {
        Ok(code) => ExitCode::from(code),
        Err(error) => {
            eprintln!("the stand-in failed: {error}");
            ExitCode::FAILURE
        }
    }
}
