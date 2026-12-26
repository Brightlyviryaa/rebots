//! Connects to the tool servers named one a line, so that `parity/sessions.mjs` can compare what
//! comes of it with TypeScript's.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::io::{BufRead, stdin};
use std::sync::Arc;
use std::time::Duration;

use rakazo_core::egress::Proxies;
use rakazo_core::failure::{Failure, Kind};
use rakazo_core::logging::{Fields, Logger, scope};
use rakazo_core::upstream::Trust;
use rakazo_mcp::network::Network;
use rakazo_mcp::session::Transport;
use rakazo_mcp::session::{Client, Server, Session};
use rakazo_mcp::tools::{Limits, Tool};
use serde_json::{Value, json};

fn shown(failure: &Failure) -> Value {
    json!({
        "name": match failure.kind {
            Kind::Named(name) => name,
            _ => "Error",
        },
        "message": failure.message,
        "code": failure.code,
        "status": failure.status,
    })
}

async fn run(case: &Value, log: Logger) -> Result<Vec<Tool>, Failure> {
    let is = |name: &str| case[name] == true;
    let network = Network {
        trust: Trust::from_env(&|name| std::env::var(name).ok()).unwrap().0,
        proxies: Arc::new(Proxies::default()),
        allow_private: is("allowPrivate"),
        log: log.clone(),
        refused: Arc::new(move |failure| {
            let what = json!({ "host": failure.code, "reason": failure.message });
            let kind = Value::from("egress.refused");
            let fields = [
                ("security.event.type", kind),
                ("security.event.metadata", what),
            ];
            log.warn("security.event", &fields);
        }),
    };
    let headers = case["headers"].as_array().into_iter().flatten();
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let headers: Vec<_> = headers.map(|it| (text(&it[0]), text(&it[1]))).collect();
    let server = Server {
        url: case["url"].as_str().unwrap(),
        transport: match case["transport"].as_str() {
            Some("sse") => Transport::Events,
            _ => Transport::Streamable,
        },
        headers: &headers,
        sign_in: None,
        local_credentials: is("localCredentials"),
    };
    let client = Client {
        name: "rakazo",
        asks: is("asks"),
    };
    let limit = Duration::from_millis(case["limit"].as_u64().unwrap());
    let session = Session::connect(server, client, network, limit).await?;
    let limits = Limits::from_env(&|name| std::env::var(name).ok());
    let tools = session.tools(limits).await;
    // What is answered beside has to leave before the connection closes.
    tokio::time::sleep(Duration::from_millis(300)).await;
    tools
}

#[tokio::main]
async fn main() {
    let log = Logger::to_sink("parity", |line| println!("{{\"log\":{line}}}"));
    let mut running = tokio::task::JoinSet::new();
    for line in stdin().lock().lines() {
        // What has ended would otherwise stay until the last one has.
        while running.try_join_next().is_some() {}
        let case: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let log = log.clone();
        let mut fields = Fields::default();
        let bindings = [("scenario", case["name"].clone()), ("user.id", "u".into())];
        fields
            .bindings
            .extend(bindings.map(|(key, value)| (key.to_owned(), value)));
        running.spawn(scope(fields, async move {
            let tools = run(&case, log).await;
            let tools = tools.map(|tools| {
                let shown = tools.iter().map(|tool| {
                    json!([
                        tool.name,
                        tool.description,
                        tool.destroys,
                        tool.only_reads == Some(true),
                        tool.input
                    ])
                });
                shown.collect::<Vec<Value>>()
            });
            let answer = match tools {
                Ok(tools) => json!({ "tools": tools }),
                Err(failure) => json!({ "error": shown(&failure) }),
            };
            println!("{}", json!({ "done": case["name"], "answer": answer }));
        }));
    }
    while running.join_next().await.is_some() {}
}
