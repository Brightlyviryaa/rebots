//! What a stored model connection holds. Mirrors `packages/adapters/src/models/model-secret.ts`.

use std::time::Instant;

use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, parse_json, trim};
use rakazo_core::logging::Level;

use crate::rpc::Services;

const CORRUPT: &str = "Stored model credential is corrupt. Connect the provider again.";
/// The largest limit, in tokens, a connection keeps.
const TOKENS_MAX: f64 = 2_147_483_647.0;
const IMAGES_MAX: f64 = 1_000.0;
/// How much thinking a model can be asked for, the least first.
pub const THINKING: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// A connection as it is stored, or only what is shown of it, with nothing in it that its shape
/// does not allow. `kind` says which.
pub type Stored = Object;

pub const KEY: &str = "api_key";
pub const SERVER: &str = "openai_compatible";
pub const SIGNED_IN: &str = "oauth";
pub const CLI: &str = "cli";

pub fn kind(stored: &Stored) -> &'static str {
    let kind = stored.get("kind").and_then(Value::as_str);
    let kinds = [KEY, SERVER, SIGNED_IN, CLI];
    let known = kinds.into_iter().find(|known| kind == Some(known));
    known.unwrap_or_default()
}

pub fn field<'a>(stored: &'a Stored, name: &str) -> &'a Value {
    stored.get(name).unwrap_or(&Value::Undefined)
}

/// The models a connection names, where it says which it offers.
pub fn enabled(stored: &Stored) -> Option<Vec<String>> {
    texts(field(stored, "enabledModelIds"))
}

pub fn texts(value: &Value) -> Option<Vec<String>> {
    let texts = value.as_array()?.iter().filter_map(Value::as_str);
    Some(texts.map(str::to_owned).collect())
}

fn whole(value: &Value, most: f64) -> Option<Value> {
    let number = value.as_number()?;
    let whole = number.fract() == 0.0 && (1.0..=most).contains(&number);
    whole.then(|| value.clone())
}

fn ids(value: &Value) -> Option<Value> {
    let ids = texts(value)?.into_iter().filter(|id| !trim(id).is_empty());
    Some(ids.map(Value::from).collect::<Vec<_>>().into())
}

fn moment(value: &Value) -> Option<Value> {
    let number = value.as_number().filter(|at| at.is_finite() && *at > 0.0)?;
    Some(number.into())
}

/// The entries of each model whose value has the shape, or nothing when none does.
fn by_model(contract: &Contract, value: &Value, shape: &str) -> Option<Value> {
    let models = value.as_object()?.iter();
    let models = models.filter(|(id, _)| !trim(id).is_empty());
    let models = models.filter_map(|(id, value)| Some((id, contract.shape(shape, value).ok()?)));
    let models: Object = models.collect();
    (!models.is_empty()).then(|| models.into())
}

/// What the server's own list says of each model, without settings only a member makes.
fn listed(contract: &Contract, value: &Value) -> Option<Value> {
    let models = by_model(contract, value, "model/listed")?;
    let models = models.as_object()?.iter().map(|(id, model)| {
        let said = model.as_object().into_iter().flat_map(Object::iter);
        let said =
            said.filter(|(name, _)| !matches!(*name, "maxImagesPerPrompt" | "thinkingLevel"));
        let said = said.map(|(name, value)| (name, value.clone()));
        (id, said.collect::<Object>())
    });
    Some(models.collect::<Object>().into())
}

fn thinking(value: &Value) -> Option<Value> {
    let mut models = Object::new();
    for (id, levels) in value.as_object()?.iter() {
        let id = trim(id);
        let Some(levels) = levels.as_array().filter(|_| !id.is_empty()) else {
            continue;
        };
        let mut known: Vec<&str> = Vec::new();
        for level in levels.iter().filter_map(Value::as_str).map(trim) {
            if THINKING.contains(&level) && !known.contains(&level) {
                known.push(level);
            }
        }
        models.insert(id, known);
    }
    (!models.is_empty()).then(|| models.into())
}

/// Reads a stored connection. Text that is no such record is a key as its member pasted it.
pub fn parse(contract: &Contract, plain: &str) -> Result<Stored, Failure> {
    let key = || Object::from_iter([("kind", KEY), ("key", plain)]);
    let corrupt = || Failure::new(CORRUPT);
    let text = trim(plain);
    if !text.starts_with('{') {
        return Ok(key());
    }
    let Ok(given) = parse_json::<Value>(text) else {
        return Ok(key());
    };
    let mut stored = Object::new();
    let mut keep = |name: &str, value: Option<Value>| {
        if let Some(value) = value {
            stored.insert(name, value);
        }
    };
    let of = |name: &str| given.at(name);
    let kind = match of("kind").as_str() {
        Some(kind @ (KEY | SERVER | SIGNED_IN | CLI)) => kind,
        // The first sign-ins were stored as the provider answered them.
        _ if of("type").as_str() == Some(SIGNED_IN) => {
            let credential = signed_in(&given).ok_or_else(corrupt)?;
            keep("kind", Some(SIGNED_IN.into()));
            keep("signInExpiresAt", moment(credential.at("refreshExpires")));
            keep("credential", Some(credential.clone()));
            return Ok(stored);
        }
        _ => return Ok(key()),
    };
    keep("kind", Some(kind.into()));
    keep("maxTokens", whole(of("maxTokens"), TOKENS_MAX));
    keep("models", by_model(contract, of("models"), "model/settings"));
    if kind == SIGNED_IN {
        if *of("reconnectRequired") == Value::Bool(true) {
            keep("reconnectRequired", Some(true.into()));
            return Ok(stored);
        }
        let credential = signed_in(of("credential")).ok_or_else(corrupt)?;
        let ends = moment(of("signInExpiresAt"));
        let ends = ends.or_else(|| moment(credential.at("refreshExpires")));
        keep("signInExpiresAt", ends);
        keep("credential", Some(credential.clone()));
        return Ok(stored);
    }
    keep("contextWindow", whole(of("contextWindow"), TOKENS_MAX));
    let cache = contract
        .shape("model/cache", of("cacheCapabilities"))
        .ok()
        .filter(|cache| !cache.is_undefined());
    keep("cacheCapabilities", cache);
    match kind {
        KEY => {
            let key = of("key").as_str().filter(|key| !key.is_empty());
            keep("key", Some(key.ok_or_else(corrupt)?.into()));
            for name in ["accountId", "gatewayId", "projectId", "region"] {
                let id = of(name).as_str().map(trim).filter(|id| !id.is_empty());
                keep(name, id.map(Value::from));
            }
            let apart = *of("zeroDataRetention") == Value::Bool(true);
            keep("zeroDataRetention", apart.then(|| true.into()));
        }
        CLI => {
            keep("enabledModelIds", ids(of("enabledModelIds")));
            keep("modelThinkingLevels", thinking(of("modelThinkingLevels")));
        }
        _ => {
            let url = of("baseUrl").as_str().map(trim);
            let url = url.filter(|url| !url.is_empty()).ok_or_else(corrupt)?;
            keep("baseUrl", Some(url.into()));
            let checked = contract.shape("model/server", &given);
            let checked = checked.map_err(|_| corrupt())?;
            for name in ["apiProtocol", "headers"] {
                let value = checked.at(name);
                keep(name, (!value.is_undefined()).then(|| value.clone()));
            }
            let key = of("apiKey").as_str().filter(|key| !key.is_empty());
            keep("apiKey", key.map(Value::from));
            let reasons = of("reasoning");
            let reasons = matches!(reasons, Value::Bool(_)).then(|| reasons.clone());
            keep("reasoning", reasons);
            keep("visionModelIds", ids(of("visionModelIds")));
            keep("enabledModelIds", ids(of("enabledModelIds")));
            let images = whole(of("maxImagesPerPrompt"), IMAGES_MAX);
            keep("maxImagesPerPrompt", images);
            keep("listedModels", listed(contract, of("listedModels")));
        }
    }
    Ok(stored)
}

/// The text a connection is stored as. A key or a sign-in without any settings stays as it was
/// given.
pub fn text(stored: &Stored) -> String {
    let alone = match kind(stored) {
        KEY => field(stored, "key"),
        SIGNED_IN => field(stored, "credential"),
        _ => &Value::Undefined,
    };
    match alone {
        Value::String(key) if stored.len() == 2 => key.clone(),
        Value::Object(_) if stored.len() == 2 => json_text(alone),
        _ => json_text::<Value>(&stored.clone().into()),
    }
}

/// What a provider answered to a sign-in, when all of it is there.
fn signed_in(credential: &Value) -> Option<&Value> {
    let text = |name: &str| credential.at(name).as_str();
    let whole = text("type") == Some(SIGNED_IN)
        && text("access").is_some()
        && text("refresh").is_some()
        && credential.at("expires").as_number().is_some();
    whole.then_some(credential)
}

/// Opens a stored connection, and logs why without what is in it.
pub async fn open(
    services: &Services,
    sealed: &str,
    id: &str,
    purpose: &'static str,
) -> Result<String, Failure> {
    let start = Instant::now();
    let opened = services.sealer.open(sealed, id).await;
    let level = if opened.is_ok() {
        Level::Info
    } else {
        Level::Warn
    };
    let took = (start.elapsed().as_secs_f64() * 1_000.0).round();
    let fields = [
        ("model.record_id", id.into()),
        ("model.read_purpose", purpose.into()),
        ("model.read_success", opened.is_ok().into()),
        ("model.read_ms", took.into()),
    ];
    services
        .log
        .emit(level, "model.credential.read", None, &fields);
    opened
}
