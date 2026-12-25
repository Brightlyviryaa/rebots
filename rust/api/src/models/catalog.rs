//! What is known of each model provider. The lists come from the TypeScript packages; the
//! environment adds to them and leaves out what this server does not offer.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use rakazo_core::js::trim;
use serde::Deserialize;

pub const ANTHROPIC: &str = "anthropic";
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignIn {
    /// How long a sign-in lasts, where every one lasts as long, in milliseconds.
    pub lifetime_ms: Option<f64>,
    /// How long before its end its member hears of it.
    pub warn_before_ms: Option<f64>,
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
    /// Whether its models keep the order the member gave them.
    #[serde(default)]
    pub preserve_model_order: bool,
    pub sign_in: Option<SignIn>,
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
#[serde(rename_all = "camelCase")]
struct Model {
    id: String,
    label: String,
    #[serde(default)]
    reasoning: bool,
    #[serde(default)]
    thinking_levels: Vec<String>,
    #[serde(default)]
    hidden: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Offered {
    provider: String,
    provider_name: String,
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

impl Offered {
    /// Whether a key alone connects it.
    fn takes_key(&self) -> bool {
        !self.placeholder
            && self.routing_fields.is_empty()
            && matches!(self.auth.as_str(), "api-key" | "both")
            && !provider(&self.provider).is_some_and(|known| known.requires_host_configuration)
    }

    fn named(&self) -> impl Iterator<Item = (&str, &str)> {
        let offered = self.models.iter().filter(|model| !model.hidden);
        offered.map(|model| (model.id.as_str(), model.label.as_str()))
    }
}

fn offered() -> impl Iterator<Item = &'static Offered> {
    LISTS.iter().flat_map(|lists| &lists.offered)
}

/// A provider an administrator can connect for everyone.
pub struct Shareable {
    pub id: &'static str,
    pub name: &'static str,
    /// The ids and names of its models; nothing for a server of the administrator's own.
    pub models: Option<Vec<(&'static str, &'static str)>>,
}

pub fn shareable_providers() -> impl Iterator<Item = Shareable> {
    let providers = offered().filter(|of| of.provider == COMPATIBLE || of.takes_key());
    let providers = providers.map(|of| Shareable {
        id: &of.provider,
        name: &of.provider_name,
        models: (of.provider != COMPATIBLE).then(|| of.named().collect()),
    });
    providers.filter(|of| of.models.as_ref().is_none_or(|models| !models.is_empty()))
}

/// Whether an administrator can connect the model for everyone with a key alone.
pub fn shareable(provider: &str, model: &str) -> bool {
    let of = offered().find(|of| of.provider == provider);
    of.is_some_and(|of| of.takes_key() && of.named().any(|(id, _)| id == model))
}

fn model(provider: &str, id: &str) -> Option<&'static Model> {
    let mut models = offered().filter(|of| of.provider == provider);
    models.find_map(|of| of.models.iter().find(|model| model.id == id))
}

/// Whether the catalog lists the model, whoever may use it.
pub fn lists(provider: &str, id: &str) -> bool {
    model(provider, id).is_some()
}

/// How much thinking a listed model can be asked for, where it thinks.
pub fn thinking_levels(provider: &str, id: &str) -> Option<&'static [String]> {
    let model = model(provider, id).filter(|model| model.reasoning)?;
    Some(&model.thinking_levels)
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
