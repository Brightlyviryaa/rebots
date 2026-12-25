//! Sites, servers, models and the credentials for them.

use std::collections::HashSet;

use rakazo_core::{hosts, js};
use url::{Url, form_urlencoded};

use super::text::decode_component;
use super::{Found, Scope, items, trimmed, truthy};
use crate::value::{Object, Value};

fn parse(value: &Value) -> Option<Url> {
    Url::parse(value.as_str()?).ok()
}

fn has_login(url: &Url) -> bool {
    !url.username().is_empty() || url.password().is_some_and(|password| !password.is_empty())
}

/// A part after `?` or `#` that is there and not empty.
fn is_given(part: Option<&str>) -> bool {
    part.is_some_and(|part| !part.is_empty())
}

fn host(url: &Url) -> &str {
    url.host_str().unwrap_or_default()
}

/// The host with its port, unless that is the scheme's own.
fn host_and_port(url: &Url) -> String {
    match url.port() {
        Some(port) => format!("{}:{port}", host(url)),
        None => host(url).into(),
    }
}

pub(super) fn https_without_port(value: &Value, _: &Scope) -> bool {
    parse(value).is_some_and(|url| url.scheme() == "https" && url.port().is_none())
}

pub(super) fn https_without_login(value: &Value, _: &Scope) -> bool {
    parse(value).is_some_and(|url| url.scheme() == "https" && !has_login(&url))
}

pub(super) fn web_address(value: &Value, _: &Scope) -> bool {
    !value.as_str().is_some_and(|text| text.ends_with('#'))
        && parse(value).is_some_and(|url| {
            matches!(url.scheme(), "https" | "http")
                && !has_login(&url)
                && !is_given(url.fragment())
        })
}

/// Where a credential may be sent: HTTPS, or plain HTTP on the person's own network where allowed.
pub(super) fn credential_origin(value: &Value, scope: &Scope) -> bool {
    let Some(url) = parse(value) else {
        return false;
    };
    if has_login(&url)
        || is_given(url.query())
        || is_given(url.fragment())
        || url.path() != "/"
        || hosts::is_cloud_metadata_host(host(&url))
    {
        return false;
    }
    let private = scope.given.get("allowPrivateHttpOrigin") == Some(&Value::Bool(true));
    url.scheme() == "https"
        || (private && url.scheme() == "http" && hosts::is_private_network_host(host(&url)))
}

pub(super) fn public_dns_name(value: &Value, scope: &Scope) -> bool {
    let name = value.as_str().unwrap_or_default();
    scope.matches("PUBLIC_DNS_NAME", name)
        && hosts::address(name).is_none()
        && !hosts::is_internal_hostname(name)
        && !hosts::is_cloud_metadata_host(name)
        && Url::parse(&format!("https://{name}")).is_ok_and(|url| host(&url) == name)
}

/// The host whose cookies are synced, from whatever a person typed.
pub(super) fn sync_host(value: &Value, scope: &Scope, found: &mut Found) -> Value {
    let normalized = normalize_sync_host(value.as_str().unwrap_or_default(), scope);
    normalized.map_or_else(
        || {
            let message = "Enter a website hostname, such as example.com";
            found.say(message, Vec::new());
            Value::Undefined
        },
        Value::from,
    )
}

fn normalize_sync_host(typed: &str, scope: &Scope) -> Option<String> {
    let mut host = js::trim(typed).to_lowercase();
    if js::length(&host) > 260 {
        return None;
    }
    if host.starts_with("http://") || host.starts_with("https://") {
        let url = Url::parse(&host).ok().filter(|url| !has_login(url))?;
        host = host_and_port(&url);
    }
    let host = host.trim_start_matches('.').trim_end_matches('/');
    if !scope.matches("HOST_PORT_PATTERN", host) {
        return None;
    }
    // Each scheme drops its own port, so both default ports read as no port.
    let scheme = if host.ends_with(":443") {
        "https"
    } else {
        "http"
    };
    let url = Url::parse(&format!("{scheme}://{host}")).ok()?;
    Some(host_and_port(&url).to_lowercase())
}

/// The origin of a site a one-time code may go to.
pub(super) fn other_site(value: &Value, scope: &Scope, found: &mut Found) -> Value {
    let site = value.as_str().unwrap_or_default();
    let origin = parse(value)
        .filter(|url| js::length(site) <= 2048 && !has_login(url) && !host(url).contains('*'))
        .map(|url| url.origin().ascii_serialization())
        .filter(|origin| {
            let target: Object = [("origin", origin.as_str())].into_iter().collect();
            scope
                .refusals("OneTimeCodeTarget", &target.into())
                .is_empty()
        });
    origin.map_or_else(
        || {
            found.say("Enter an HTTPS site without credentials", Vec::new());
            Value::Undefined
        },
        Value::from,
    )
}

const BASE: &str = "http://rakazo.invalid";

/// A path in the app itself, which no other part of the server answers.
pub(super) fn same_origin_path(value: &Value, scope: &Scope) -> bool {
    let odd = |character: char| character == '\\' || js::is_space(character);
    let resolve = |path: &str| {
        if !path.starts_with('/') || path.starts_with("//") || path.contains(odd) {
            return None;
        }
        let url = Url::parse(BASE).ok()?.join(path).ok()?;
        (url.origin().ascii_serialization() == BASE).then(|| url.path().to_owned())
    };
    let Some(path) = resolve(value.as_str().unwrap_or_default()) else {
        return false;
    };
    // The server decodes a path once more, so what it then names counts too.
    let decoded = decode_component(&path)
        .and_then(|decoded| resolve(&decoded.to_lowercase().replace(' ', "%20")));
    let Some(decoded) = decoded else {
        return false;
    };
    let mut collapsed = decoded.clone();
    while collapsed.contains("//") {
        collapsed = collapsed.replace("//", "/");
    }
    let reserved = |path: &str| {
        scope.list("RESERVED_PREFIXES").any(|prefix| {
            path.strip_prefix(prefix)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    };
    ![path.to_lowercase(), decoded, collapsed]
        .iter()
        .any(|path| reserved(path))
}

/// Parameters a person adds to a sign-in address, none of which the sign-in sets itself.
pub(super) fn oauth_parameters(value: &Value, scope: &Scope) -> bool {
    let text = trimmed(value);
    // One `?` is the rule's to drop, and another the parser's.
    let text = text.strip_prefix('?').unwrap_or(text);
    let text = text.strip_prefix('?').unwrap_or(text);
    let mut names = form_urlencoded::parse(text.as_bytes());
    !names.any(|(name, _)| {
        scope
            .list("MCP_OAUTH_FLOW_PARAMS")
            .any(|taken| taken == name)
    })
}

pub(super) fn connection_tool_value(value: &Value, scope: &Scope) -> bool {
    if value.at("matchKind").as_str() != Some("connection_tool") {
        return true;
    }
    let text = value.at("matchValue").as_str().unwrap_or_default();
    text.strip_prefix(scope.text("CONNECTION_TOOL_PREFIX"))
        .and_then(|json| js::parse_json::<Value>(json).ok())
        .is_some_and(|action| scope.refusals("ScopedBatchAction", &action).is_empty())
}

/// Whether a model's longest answer is shorter than all it can hold.
pub(super) fn output_leaves_room(value: &Value) -> bool {
    let Some(output) = value.at("maxTokens").as_number() else {
        return true;
    };
    match value.at("contextWindow") {
        Value::Undefined => true,
        Value::Number(window) => output < *window,
        _ => output < 0.0,
    }
}

pub(super) fn backup_models(value: &Value, _: &Scope, found: &mut Found) {
    let mut seen = HashSet::new();
    for (index, choice) in items(value).iter().enumerate() {
        // The same model may run on two connections, so a pinned connection is part of it.
        let names = ["provider", "modelId", "credentialId", "creditOfferingId"];
        if !seen.insert(names.map(|name| choice.at(name).as_str())) {
            found.say("Backup models must be unique", vec![index.into()]);
        }
    }
}

pub(super) fn server_url(value: &Value, scope: &Scope, found: &mut Found) {
    if value.at("provider").as_str() == Some(scope.text("OPENAI_COMPATIBLE_PROVIDER_ID"))
        && trimmed(value.at("baseUrl")).is_empty()
    {
        found.at("baseUrl", "Enter a server URL.");
    }
}

pub(super) fn model_settings(value: &Value, scope: &Scope, found: &mut Found) {
    if !output_leaves_room(value) {
        let message = "Maximum output tokens must leave room for input";
        found.at("maxTokens", message);
    }
    // Whether the provider needs an id is its own call, so a blank one is left to it.
    let fields = scope.schema("ModelRoutingFieldSchema");
    for field in fields
        .map(|id| scope.contract.names(id))
        .unwrap_or_default()
    {
        let id = trimmed(value.at(field));
        if !id.is_empty() && !scope.matches("MODEL_ROUTING_ID", id) {
            found.at(field, scope.text("MODEL_ROUTING_ID_MESSAGE"));
        }
    }
    let blank = |key| trimmed(value.at(key)).is_empty();
    if value.at("provider").as_str() == Some(scope.text("OPENAI_COMPATIBLE_PROVIDER_ID")) {
        if blank("baseUrl") {
            found.at(
                "baseUrl",
                "Base URL is required for OpenAI-compatible models",
            );
        }
        if blank("modelId") {
            found.at(
                "modelId",
                "Model id is required for OpenAI-compatible models",
            );
        }
        return;
    }
    if *value.at("cli") == Value::Bool(true) {
        if !blank("apiKey") {
            let message = "CLI connections use the CLI's own sign-in, not an API key";
            found.at("apiKey", message);
        }
        return;
    }
    const SHORT: &str = "API key must contain at least 8 characters";
    if blank("apiKey") {
        // An existing connection saves its other settings without a new key.
        if value.at("maxTokens").is_undefined() && !truthy(value, "credentialId") {
            found.at("apiKey", SHORT);
        }
    } else if js::length(trimmed(value.at("apiKey"))) < 8 {
        found.at("apiKey", SHORT);
    }
}

/// Kinds of credential that no site belongs to.
fn is_siteless(kind: &str) -> bool {
    matches!(kind, "command" | "card" | "contact")
}

pub(super) fn site_required(value: &Value, _: &Scope, found: &mut Found) {
    let kind = value.at("auth").at("type").as_str().unwrap_or_default();
    if !is_siteless(kind) && !truthy(value, "origin") {
        found.at("origin", "A site is required");
    }
}

/// Why a credential's name cannot be the name of a command's variable.
fn variable_problem(name: &str, scope: &Scope) -> Option<String> {
    let variable = name.to_uppercase().replace('-', "_");
    if !scope.matches("AGENT_SECRET_NAME_PATTERN", &variable) {
        return Some(format!(
            "${variable} is not a valid environment variable name"
        ));
    }
    let mut names = scope.list("RESERVED_COMMAND_VARIABLE_NAMES");
    let mut prefixes = scope.list("RESERVED_COMMAND_VARIABLE_PREFIXES");
    let reserved =
        names.any(|name| name == variable) || prefixes.any(|prefix| variable.starts_with(prefix));
    reserved.then(|| {
        format!(
            "${variable} is reserved and cannot be used as a command variable; choose another name"
        )
    })
}

pub(super) fn secret_destination(value: &Value, scope: &Scope, found: &mut Found) {
    let kind = value.at("auth").at("type").as_str().unwrap_or_default();
    let origin = value.at("origin");
    if is_siteless(kind) {
        if truthy(value, "origin") {
            let what = if kind == "command" {
                "command variable"
            } else {
                kind
            };
            found.at(
                "origin",
                format!("A {what} has no site; leave origin empty"),
            );
        }
        if kind == "command" {
            let name = value.at("name").as_str().unwrap_or_default();
            if let Some(problem) = variable_problem(name, scope) {
                found.at("name", problem);
            }
        }
        return;
    }
    if !origin.is_truthy() {
        // Said as missing: "Expected an HTTPS origin" reads as a bad value, and models resend it.
        found.at("origin", scope.text("BOT_SECRET_ORIGIN_MISSING_MESSAGE"));
        return;
    }
    let refusals = scope.refusals("originSchema", origin);
    if !refusals.is_empty() {
        for message in refusals {
            found.at("origin", message);
        }
        return;
    }
    // Plain HTTP on a private network is for API credentials only: a login is typed into a page.
    if kind == "login" && !parse(origin).is_some_and(|url| url.scheme() == "https") {
        found.at("origin", "Website logins require an HTTPS origin");
    }
}
