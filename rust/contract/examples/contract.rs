//! The Rust side of `parity/compare.mjs`: takes one case per line, answers one per line.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{BufRead, BufWriter, Write};

use rakazo_contract::{Contract, rpc};
use serde_json::{Value, json};

fn answer(contract: &Contract, line: &str) -> String {
    let [side, path, body]: [String; 3] = serde_json::from_str(line).expect("a case");
    match side.as_str() {
        "hosts" => return hosts(&body),
        "zones" => return zones(&body),
        _ => {}
    }
    let procedure = || contract.procedure(&path).expect("a procedure");
    let Ok(value) = rpc::decode(&body) else {
        return "malformed".into();
    };
    let checked = match side.as_str() {
        "shape" => contract.shape(&path, &value),
        "input" => procedure().input(value),
        "event" => procedure().event(value),
        _ => procedure().output(value),
    };
    match checked {
        Ok(value) => rpc::encode(&value),
        Err(issues) => format!("refused {}", rpc::encode(&rpc::public_issues(issues))),
    }
}

fn zones(names: &str) -> String {
    let known = |name: &&str| rakazo_core::zones::find(name).is_some();
    names.split(' ').filter(known).collect::<Vec<_>>().join(" ")
}

fn hosts(host: &str) -> String {
    use rakazo_core::hosts as is;
    let answers: Value = json!([
        is::normalize(host),
        is::address(host).map_or(0, |address| if address.is_ipv4() { 4 } else { 6 }),
        is::is_loopback_address(host),
        is::is_link_local_address(host),
        is::is_non_public_address(host),
        is::is_documentation_address(host),
        is::is_private_network_address(host),
        is::is_localhost_or_loopback_ip(host),
        is::is_loopback_host(host),
        is::is_private_network_host(host),
        is::is_internal_hostname(host),
        is::is_cloud_metadata_host(host),
        is::is_blocked_hostname(host),
        is::secure_http_origin(&format!("http://{host}/")),
    ]);
    answers.to_string()
}

fn main() {
    let contract = Contract::load().expect("the contract");
    let mut out = BufWriter::new(std::io::stdout().lock());
    for line in std::io::stdin().lock().lines() {
        let answer = answer(&contract, &line.expect("a line"));
        writeln!(out, "{answer}").expect("the reader is there");
    }
}
