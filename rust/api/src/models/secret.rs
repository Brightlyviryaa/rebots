//! What a stored model connection holds. Mirrors `packages/adapters/src/models/model-secret.ts`.

use rakazo_contract::Contract;
use rakazo_contract::value::Value;
use rakazo_core::js::{parse_json, trim};

/// The models a custom server's connection was saved with; nothing where it names none, and an
/// empty list for a connection of another kind or one that makes no sense.
pub fn enabled_models(contract: &Contract, plain: &str) -> Option<Vec<String>> {
    let none = Some(Vec::new());
    let Ok(secret) = parse_json::<Value>(trim(plain)) else {
        return none;
    };
    let text = |name: &str| secret.at(name).as_str();
    let server = text("kind") == Some("openai_compatible")
        && text("baseUrl").is_some_and(|url| !trim(url).is_empty())
        && contract.shape("model/server", &secret).is_ok();
    if !server {
        return none;
    }
    let ids = secret.at("enabledModelIds").as_array()?.iter();
    let ids = ids
        .filter_map(Value::as_str)
        .filter(|id| !trim(id).is_empty());
    Some(ids.map(str::to_owned).collect())
}
