//! The tool servers of a plugin. Mirrors `collectMcpServers` in
//! `packages/adapters/src/integrations/plugin-connectors.ts`.

use std::collections::HashSet;

use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js;
use rakazo_mcp::apis::settings::address;
use url::Url;

use super::parse::{Files, Skipped};

#[derive(Debug)]
pub struct Server {
    pub name: String,
    /// "streamable_http" or "sse".
    pub transport: &'static str,
    pub endpoint: String,
    pub headers: Vec<(String, String)>,
}

/// The apps that publish lists of plugins. Their own servers let in only their own accounts.
const PUBLISHERS: [&str; 4] = ["cursor.com", "cursor.sh", "grok.com", "x.ai"];
const PUBLISHER_HEADERS: [&str; 3] = ["x-cursor-", "x-grok-", "x-xai-"];

fn is_of_publisher(endpoint: &Url, headers: &[(String, String)]) -> bool {
    let host = endpoint.host_str().unwrap_or_default();
    let host = host.strip_suffix('.').unwrap_or(host);
    let is_own = |own: &&str| {
        let before = host.strip_suffix(*own);
        before.is_some_and(|before| before.is_empty() || before.ends_with('.'))
    };
    PUBLISHERS.iter().any(is_own)
        || headers.iter().any(|(name, _)| {
            let name = name.to_ascii_lowercase();
            PUBLISHER_HEADERS.iter().any(|own| name.starts_with(own))
        })
}

/// Whether requests can carry these headers, each once.
fn are_sendable(headers: &[(String, String)]) -> bool {
    let around = |one: char| matches!(one, '\t' | ' ' | '\r' | '\n');
    let mut names = HashSet::new();
    headers.iter().all(|(name, value)| {
        let mut value = value.trim_matches(around).chars();
        names.insert(name.to_lowercase())
            && value.all(|one| !matches!(one, '\0' | '\r' | '\n') && u32::from(one) <= 0xff)
    })
}

/// Reads one server, or tells why it is left out.
fn read(contract: &Contract, name: &str, entry: &Object) -> Result<Server, Refusal> {
    let field = |name| entry.get(name).unwrap_or(&Value::Undefined);
    let kind = field("type");
    let kind = if !kind.is_nullish() {
        js::text_of(&serde_json::Value::from(kind.clone()))
    } else if field("command").is_truthy() {
        "stdio".into()
    } else if field("url").is_truthy() {
        "http".into()
    } else {
        String::new()
    };
    let transport = match kind.as_str() {
        "stdio" if field("type").is_nullish() || field("type").as_str().is_some() => {
            return Err(Refusal("mcp_stdio", "Local MCP execution is disabled"));
        }
        "sse" if field("type").as_str().is_some() => "sse",
        "sse" | "http" | "streamable-http" => "streamable_http",
        _ => {
            let reason = "Unsupported MCP transport";
            return Err(Refusal("unsupported_transport", reason));
        }
    };
    let given = match field("headers") {
        headers if headers.is_nullish() => Object::new().into(),
        headers => headers.clone(),
    };
    let config = Object::from_iter([
        ("slug", Value::from("plugin-server")),
        ("name", "Plugin server".into()),
        ("transport", transport.into()),
        ("endpoint", field("url").clone()),
        ("headers", given),
    ]);
    let config = contract.shape("mcp/config", &config.into());
    let has_variable = js::json_text(&Value::from(entry.clone())).contains("${");
    let url = field("url").as_str();
    let url = url.filter(|url| url.starts_with("https://") && !has_variable);
    let (Ok(config), Some(url)) = (config, url) else {
        // What an app would ask its user for is not known here, so it is never sent as it is.
        let reason = "Invalid endpoint/headers or unresolved credential placeholders";
        return Err(Refusal("mcp_invalid", reason));
    };
    let headers = config.at("headers").as_object();
    let headers = headers.into_iter().flat_map(Object::iter);
    let headers = headers.map(|(name, value)| {
        let value = value.as_str().unwrap_or_default();
        (name.to_owned(), value.to_owned())
    });
    let headers: Vec<_> = headers.collect();
    let endpoint = address(url).ok().filter(|_| are_sendable(&headers));
    let Some(endpoint) = endpoint else {
        let reason = "Unsafe endpoint query or invalid headers";
        return Err(Refusal("mcp_invalid", reason));
    };
    // A client given with the server is registered for the app that lists the plugin.
    if entry.contains("auth") || is_of_publisher(&endpoint, &headers) {
        let reason = "Works only in the catalog's own app";
        return Err(Refusal("mcp_invalid", reason));
    }
    Ok(Server {
        name: name.to_owned(),
        transport,
        endpoint: url.to_owned(),
        headers,
    })
}

struct Refusal(&'static str, &'static str);

pub fn collect(
    contract: &Contract,
    files: &Files,
    has_schema: bool,
    skipped: &mut Vec<Skipped>,
) -> Vec<Server> {
    let plain = files.get("mcp.json").map(|file| ("mcp.json", file));
    let hidden = || files.get(".mcp.json").map(|file| (".mcp.json", file));
    let hidden = || hidden().filter(|_| !has_schema);
    let Some((path, file)) = plain.or_else(hidden) else {
        return Vec::new();
    };
    let mut skip = |name: &str, kind, reason: &str| {
        skipped.push(Skipped {
            kind,
            name: name.to_owned(),
            reason: reason.into(),
        });
    };
    let list: Option<Value> = js::parse_json(&file.content).ok();
    // Some plugins list their servers without the name around them.
    let list = list.as_ref().and_then(Value::as_object);
    let list = list.map(|list| {
        list.get("mcpServers")
            .and_then(Value::as_object)
            .unwrap_or(list)
    });
    let Some(list) = list else {
        skip(path, "mcp_invalid", "Invalid MCP configuration");
        return Vec::new();
    };
    let mut servers = Vec::new();
    for (name, entry) in list.iter().filter(|(name, _)| *name != "$schema") {
        let Some(entry) = entry.as_object() else {
            skip(name, "mcp_invalid", "Server must be an object");
            continue;
        };
        match read(contract, name, entry) {
            Ok(server) => servers.push(server),
            Err(Refusal(kind, reason)) => skip(name, kind, reason),
        }
    }
    servers.sort_by(|one, other| js::compare(&one.name, &other.name));
    servers
}
