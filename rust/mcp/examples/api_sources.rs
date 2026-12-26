//! Reads the descriptions of APIs given one a line, or asks the sources named in it, so that
//! `parity/sources.mjs` can compare what comes of it with TypeScript's.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::io::{BufRead, stdin};
use std::sync::Arc;

use rakazo_core::egress::Proxies;
use rakazo_core::failure::{Failure, Kind};
use rakazo_core::js;
use rakazo_core::logging::Logger;
use rakazo_core::upstream::Trust;
use rakazo_mcp::apis::settings::{self, Auth, Kind as Api, read_headers};
use rakazo_mcp::apis::source::Source;
use rakazo_mcp::apis::{graphql, openapi};
use rakazo_mcp::network::Network;
use rakazo_mcp::tools::Limits;
use serde_json::{Map, Value, json};
use url::Url;

fn failed(failure: &Failure) -> Value {
    let is_setup = failure.is(rakazo_mcp::failure::SETUP);
    let kind = match failure.kind {
        Kind::Named(name) if !is_setup => name,
        _ if is_setup => "setup",
        _ => "Error",
    };
    json!({ "failed": kind, "message": failure.message })
}

/// Reads a description without asking anybody for it.
fn read(asked: &Value) -> Result<Value, Failure> {
    let from = asked["source"].as_str().unwrap();
    let text = || asked["text"].as_str().unwrap();
    let given = |name: &str| asked["config"].get(name);
    let kind = asked["do"].as_str().unwrap();
    if kind == "server" {
        let config = settings::of_server("custom", given("auth"), given("headers"))?;
        return Ok(json!({ "source": from, "config": js::json_text(&config.all) }));
    }
    let auth = Auth::read(given("auth"))?;
    let headers = read_headers(given("headers"))?;
    let (api, source, operations) = match kind {
        "openapi" => {
            let tools = openapi::import(&openapi::read(text())?, &Url::parse(from).unwrap())?;
            (Api::Rest, tools.base, Some(tools.operations))
        }
        "graphql" => {
            let tools = graphql::import(from, &graphql::read(text())?)?;
            (Api::Graphql, tools.base, Some(tools.operations))
        }
        _ => (Api::Rest, from.to_owned(), given("operations").cloned()),
    };
    let config = settings::of_api(api, auth, headers, operations.as_ref())?;
    Ok(json!({ "source": source, "config": js::json_text(&config.all) }))
}

async fn ask(asked: &Value, network: Network) -> Result<Value, Failure> {
    let source = Source {
        address: asked["source"].as_str().unwrap(),
        credential: asked["credential"].as_str(),
        network,
    };
    let none = Map::new();
    let config = asked["config"].as_object().unwrap_or(&none);
    let checked = match asked["ask"].as_str().unwrap() {
        "server" => {
            let limits = Limits::from_env(&|_| None);
            source.server("custom", config, limits).await?
        }
        "graphql" => source.graphql(config).await?,
        _ => source.rest(config).await?,
    };
    let config = js::json_text(&checked.config);
    Ok(json!({ "source": checked.address, "config": config }))
}

#[tokio::main]
async fn main() {
    let env = |name: &str| std::env::var(name).ok();
    let log = Logger::to_sink("parity", |line: &str| println!("{{\"log\":{line}}}"));
    let (trust, _) = Trust::from_env(&env).unwrap();
    let mut asking = tokio::task::JoinSet::new();
    for line in stdin().lock().lines() {
        let asked: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let network = Network {
            trust: trust.clone(),
            proxies: Arc::new(Proxies::default()),
            allow_private: asked["allows"].as_bool().unwrap_or_default(),
            log: log.clone(),
            refused: Arc::new(|_: &Failure| {}),
        };
        let work = async move {
            let answer = match asked["ask"].is_string() {
                true => ask(&asked, network).await,
                false => read(&asked),
            };
            let answer = answer.unwrap_or_else(|failure| failed(&failure));
            println!("{}", json!({ "done": asked["name"], "answer": answer }));
        };
        asking.spawn(work);
        while asking.try_join_next().is_some() {}
    }
    asking.join_all().await;
}
