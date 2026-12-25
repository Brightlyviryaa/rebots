#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::net::Ipv4Addr;

use rakazo_contract::{Contract, rpc, value::Value as Sent};
use rakazo_core::hosts;
use serde_json::{Value, json};

#[test]
fn every_rule_of_the_contract_has_a_rust_version() {
    let contract = Contract::load().unwrap();
    let threads = contract.procedure("threads/send").unwrap();
    let issues = threads.input(Sent::Undefined).unwrap_err();
    assert_eq!(
        rpc::encode(&rpc::public_issues(issues)),
        r#"{"json":{"issues":[{"message":"Invalid input: expected object, received undefined","path":[]}]}}"#
    );
}

/// The rules on hosts use this side's own lists, so a changed list there must change here too.
#[test]
fn the_guarded_addresses_are_the_same_on_both_sides() {
    let contract: Value = serde_json::from_str(include_str!("../generated/contract.json")).unwrap();
    let given = |rule: &str| {
        let nodes = contract["nodes"].as_array().unwrap().iter();
        let mut checks = nodes.filter_map(|node| node["checks"].as_array()).flatten();
        checks
            .find(|check| check["rule"] == rule)
            .expect("the rule")["given"]
            .clone()
    };
    let private = hosts::PRIVATE.iter().map(
        |(network, bits)| json!({"network": u32::from(*network), "mask": u32::MAX << (32 - *bits)}),
    );
    for rule in ["7ebf547ce8", "b0011dfed4"] {
        let given = given(rule);
        assert_eq!(given["CLOUD_METADATA_NAMES"], json!(hosts::METADATA_NAMES));
        let addresses: Vec<u32> = hosts::METADATA_IPV4
            .into_iter()
            .map(Ipv4Addr::to_bits)
            .collect();
        assert_eq!(given["CLOUD_METADATA_IPV4"], json!(addresses));
        assert_eq!(
            given["AWS_IMDS_IPV6"],
            json!(hosts::METADATA_IPV6.segments())
        );
    }
    assert_eq!(
        given("7ebf547ce8")["PRIVATE_NETWORK_IPV4"],
        private.collect::<Value>()
    );
}
