//! Finds services that have an API or a tool server. Mirrors
//! `packages/core/src/integrations/integration-catalog-search.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_core::patterns::Pattern;
use url::Url;

use super::directory::{Directory, short};
use crate::rpc::Call;
use crate::rpc::error::Error;

const PUBLIC: &str = "https://integrations.sh";
const WAYS: usize = 24;
const CATALOG: Directory = Directory {
    name: "Integration catalog",
    most: 8,
    most_bytes: 1_000_000,
};

static BEARER: Pattern = Pattern::new(r":\s*bearer\b", "i");

fn failed(message: &str) -> Error {
    Failure::new(message).into()
}

/// Searches the operator's catalog, or the public one where a member asks for that.
pub async fn search(call: &Call, query: &str, in_public: bool) -> Result<Value, Error> {
    let own = call.services.site.integrations_catalog.as_deref();
    let Some(base) = own.or(in_public.then_some(PUBLIC)) else {
        return Ok(answer(false, Vec::new()));
    };
    let query = trim(query);
    if query.is_empty() {
        return Ok(answer(true, Vec::new()));
    }
    let mut url = Url::parse(base).map_err(|_| failed("Invalid URL"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(failed("Integration catalog URL must use HTTP or HTTPS"));
    }
    if !url.path().ends_with('/') {
        let path = format!("{}/", url.path());
        url.set_path(&path);
    }
    let url = url.join("api/search").map_err(|_| failed("Invalid URL"))?;
    let found = CATALOG.search(call, url, query).await?;
    let found = found.at("results").as_array();
    let found = found.ok_or_else(|| CATALOG.invalid())?;
    Ok(answer(
        true,
        found.iter().take(CATALOG.most).filter_map(shown).collect(),
    ))
}

fn answer(enabled: bool, results: Vec<Value>) -> Value {
    Object::from_iter([
        ("enabled", Value::from(enabled)),
        ("results", results.into()),
    ])
    .into()
}

fn shown(found: &Value) -> Option<Value> {
    let domain = short(found.at("domain"), 253)?;
    let ways = found.at("surfaces").as_array().unwrap_or_default();
    let ways: Vec<Value> = ways.iter().take(WAYS).filter_map(way).collect();
    let name = short(found.at("name"), 120);
    let description = short(found.at("description"), 500);
    let shown = Object::from_iter([
        ("name", Value::from(name.unwrap_or_else(|| domain.clone()))),
        ("domain", domain.into()),
        ("description", description.unwrap_or_default().into()),
        ("pageUrl", address(found.at("url")).into()),
        ("surfaces", ways.into()),
    ]);
    Some(shown.into())
}

/// One of the ways to reach a service.
fn way(way: &Value) -> Option<Value> {
    let kind = way.at("kind").as_str()?;
    if !matches!(kind, "mcp" | "openapi" | "graphql" | "cli") {
        return None;
    }
    let slug = short(way.at("slug"), 120)?;
    let source = address(way.at("url"));
    let is_secure = source
        .as_ref()
        .is_some_and(|url| url.starts_with("https://"));
    let way = Object::from_iter([
        ("kind", Value::from(kind)),
        ("slug", slug.into()),
        ("auth", auth(way.at("auth"), kind == "mcp" && is_secure)),
        ("source", source.into()),
    ]);
    Some(way.into())
}

/// How to sign in, where that is known. Only a tool server signs people in; what else says that it
/// does takes a token.
fn auth(given: &Value, signs_in: bool) -> Value {
    if given.as_object().is_none() {
        return Value::Null;
    }
    let kind = short(given.at("kind"), 40)
        .unwrap_or_default()
        .to_lowercase();
    let note = short(given.at("note"), 500);
    let signs_in_elsewhere = matches!(kind.as_str(), "oauth" | "oauth2");
    let header = short(given.at("header"), 200).unwrap_or_default();
    let name = trim(header.split(':').next().unwrap_or_default());
    let takes_token = name.eq_ignore_ascii_case("authorization") && BEARER.is_in(&header);
    let (way, name) = if kind == "none" {
        ("none", None)
    } else if signs_in_elsewhere && signs_in {
        ("oauth", None)
    } else if !name.is_empty() && !takes_token {
        ("header", Some(name))
    } else if takes_token
        || signs_in_elsewhere
        || matches!(kind.as_str(), "bearer" | "token" | "mixed")
        || note.is_some()
    {
        ("bearer", None)
    } else {
        return Value::Null;
    };
    Object::from_iter([
        ("type", Value::from(way)),
        ("headerName", name.into()),
        ("note", note.into()),
    ])
    .into()
}

fn address(value: &Value) -> Option<String> {
    let url = Url::parse(&short(value, 2_048)?).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.into())
}
