//! What is known of each model provider. The lists come from the TypeScript packages; the
//! environment adds to them and leaves out what this server does not offer.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use rakazo_core::js::trim;
use serde::Deserialize;

pub const COMPATIBLE: &str = "openai-compatible";
pub const LOCAL: &str = "local";
pub const OPENROUTER: &str = "openrouter";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OnServer {
    /// The setting that holds this server's own key.
    pub key_env: String,
    pub default_model: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostCredentials {
    pub source: String,
    #[serde(default)]
    pub resolved_at_request: bool,
}

/// What is known of a provider beyond its models.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    pub deployment: Option<OnServer>,
    pub host_credentials: Option<HostCredentials>,
    #[serde(default)]
    requires_host_configuration: bool,
    /// A small, cheap model that checks actions where nobody chose one for it.
    pub review_model: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Computer {
    /// The settings without which it cannot be used.
    pub required: Vec<String>,
    pub offers_host_computer: bool,
}

/// A model that only decides, which checks actions for a fraction of the price.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionModel {
    provider: String,
    ids: Vec<String>,
    /// The setting that holds this server's own key for it.
    pub key_env: Option<String>,
}

#[derive(Deserialize)]
pub struct Changelog {
    pub known: Vec<String>,
    pub hidden: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Facts {
    changelog: Changelog,
    computers: HashMap<String, Computer>,
    decision_models: Vec<DecisionModel>,
    models: HashMap<String, Provider>,
}

#[derive(Deserialize)]
struct Model {
    id: String,
    #[serde(default)]
    hidden: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Offered {
    provider: String,
    auth: String,
    #[serde(default)]
    placeholder: bool,
    #[serde(default)]
    routing_fields: Vec<serde_json::Value>,
    models: Vec<Model>,
}

struct Lists {
    facts: Facts,
    offered: Vec<Offered>,
}

static LISTS: LazyLock<Option<Lists>> = LazyLock::new(|| {
    Some(Lists {
        facts: serde_json::from_str(include_str!("../../generated/providers.json")).ok()?,
        offered: serde_json::from_str(include_str!("../../generated/models.json")).ok()?,
    })
});

fn facts() -> Option<&'static Facts> {
    LISTS.as_ref().map(|lists| &lists.facts)
}

pub fn provider(id: &str) -> Option<&'static Provider> {
    facts()?.models.get(id)
}

pub fn computer(kind: &str) -> Option<&'static Computer> {
    facts()?.computers.get(kind)
}

pub fn changelog() -> Option<&'static Changelog> {
    facts().map(|facts| &facts.changelog)
}

pub fn decision_model(provider: &str, id: &str) -> Option<&'static DecisionModel> {
    let is = |model: &&DecisionModel| {
        model.provider == provider && model.ids.iter().any(|known| known == id)
    };
    facts()?.decision_models.iter().find(is)
}

/// The name a provider goes by now.
pub fn canonical(provider: &str) -> &str {
    match provider {
        "azure-openai-responses" => "azure",
        provider => provider,
    }
}

/// The names a provider's connections may be stored under.
pub fn stored(provider: &str) -> Vec<&str> {
    match canonical(provider) {
        "azure" => vec!["azure", "azure-openai-responses"],
        _ => vec![provider],
    }
}

/// The id, unless it names nothing.
pub fn usable(id: Option<&str>) -> Option<&str> {
    let id = trim(id?);
    (!matches!(id, "" | "null" | "undefined")).then_some(id)
}

/// The providers people may connect here; nothing stands for all.
pub fn allowed(setting: &str) -> Option<HashSet<String>> {
    let names = setting.split(',').map(|name| trim(name).to_lowercase());
    let names = names.map(|name| canonical(&name).to_owned());
    let names: HashSet<_> = names.filter(|name| !name.is_empty()).collect();
    (!names.is_empty()).then_some(names)
}

/// Whether an administrator can connect the model for everyone with a key alone.
pub fn shareable(provider: &str, model: &str) -> bool {
    let offered = LISTS.as_ref().map(|lists| lists.offered.iter());
    let offered = offered
        .into_iter()
        .flatten()
        .find(|of| of.provider == provider);
    offered.is_some_and(|of| {
        let listed = of
            .models
            .iter()
            .any(|known| known.id == model && !known.hidden);
        listed
            && !of.placeholder
            && of.routing_fields.is_empty()
            && matches!(of.auth.as_str(), "api-key" | "both")
            && !self::provider(provider).is_some_and(|known| known.requires_host_configuration)
    })
}

/// Whether the catalog lists the model, whoever may use it.
pub fn lists(provider: &str, model: &str) -> bool {
    let offered = LISTS.as_ref().map(|lists| lists.offered.iter());
    let mut offered = offered
        .into_iter()
        .flatten()
        .filter(|of| of.provider == provider);
    offered.any(|of| of.models.iter().any(|known| known.id == model))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_the_lists() {
        assert!(LISTS.is_some());
        assert!(shareable(OPENROUTER, "anthropic/claude-haiku-5.5"));
        assert!(!shareable(COMPATIBLE, "custom"));
        assert!(!shareable("openai-codex", "gpt-6-luna"));
        assert_eq!(usable(Some(" null ")), None);
        assert_eq!(stored("azure"), stored("azure-openai-responses"));
        assert_eq!(allowed(" , "), None);
    }
}
