//! What is known of each model provider. The lists come from the TypeScript packages; the
//! environment adds to them and leaves out what this server does not offer.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{parse_json, trim};
use serde::Deserialize;

use super::entry::Entry;

pub const ANTHROPIC: &str = "anthropic";
pub const CLAUDE_CODE: &str = "claude-code";
/// OpenAI's models on a ChatGPT plan.
pub const CODEX: &str = "openai-codex";
pub const CLAUDE: &str = "anthropic";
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

/// A read-only request that tells a key the provider refuses from one that works.
#[derive(Deserialize)]
pub struct KeyCheck {
    pub url: String,
    /// The headers it is sent with; the key goes at the end of the one that is not complete.
    pub headers: HashMap<String, String>,
}

/// A model that makes pictures or videos.
#[derive(Clone, Debug, Deserialize)]
pub struct MediaModel {
    pub id: String,
    pub label: String,
}

#[derive(Deserialize)]
pub struct MediaList {
    /// What runs where a member chose none.
    pub default: MediaModel,
    /// All of them; nothing where the provider has to be asked.
    pub models: Option<Vec<MediaModel>>,
}

/// The pictures and videos a connection to a provider makes.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Media {
    pub images: Option<MediaList>,
    pub video: Option<MediaList>,
    /// Chat models that make pictures themselves.
    pub main_models: Vec<String>,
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
    pub key_check: Option<KeyCheck>,
    pub media: Option<Media>,
    /// The model a member is offered first.
    pub recommended: Option<String>,
    /// Models it refuses to run for every new account.
    #[serde(default)]
    pub unserved: Vec<String>,
}

/// A program on the server that runs models itself.
#[derive(Deserialize)]
pub struct Agent {
    pub id: String,
    pub label: String,
    /// Whether it takes pictures.
    pub images: bool,
    /// What a member sees of it, where they can connect it.
    pub connection: Option<AgentConnection>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentConnection {
    pub display_name: String,
    pub hint: String,
    pub billing: String,
    pub sign_in_command: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Computer {
    /// The settings without which it cannot be used.
    pub required: Vec<String>,
    pub offers_host_computer: bool,
    /// Whether no host backs it, so that nothing can be done with it.
    pub unavailable: bool,
    /// Whether a person can open a shell on it.
    pub terminal: bool,
    /// Whether one on the current image can take its place, keeping its files.
    pub in_place_update: bool,
    /// Whether stopping it without a save clears what it was running.
    pub force_restart: bool,
    /// Whether it is the person's own machine.
    pub runs_on_user_machine: bool,
    pub screen: Screen,
}

#[derive(Clone, Copy, Deserialize)]
pub struct Screen {
    pub width: u32,
    pub height: u32,
}

/// A stored kind no provider declares any more reads as a plain remote Linux computer.
static UNDECLARED: Computer = Computer {
    required: Vec::new(),
    offers_host_computer: false,
    unavailable: false,
    terminal: false,
    in_place_update: true,
    force_restart: false,
    runs_on_user_machine: false,
    screen: Screen {
        width: 1280,
        height: 800,
    },
};

/// A model that only decides, which checks actions for a fraction of the price.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DecisionModel {
    provider: String,
    ids: Vec<String>,
    /// The setting that holds this server's own key for it.
    pub key_env: Option<String>,
    /// How pickers show it, where members can choose it.
    catalog: Option<serde_json::Value>,
}

#[derive(Deserialize)]
pub struct Changelog {
    pub known: Vec<String>,
    pub hidden: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Facts {
    /// Where the providers themselves answer, without slashes at the end.
    addresses: HashMap<String, Vec<String>>,
    agents: Vec<Agent>,
    changelog: Changelog,
    computers: HashMap<String, Computer>,
    decision_models: Vec<DecisionModel>,
    /// Where a provider lists the models it has now, for a member's key to ask.
    lists: HashMap<String, String>,
    models: HashMap<String, Provider>,
}

/// A model the lists hold.
pub struct Model {
    pub entry: Entry,
    /// Whether agents cannot run it, so that nobody new is offered it.
    hidden: bool,
    /// What an unlisted model close to it can do, where that differs from the entry.
    like: Option<Object>,
    /// Whether only runs judge an unlisted model by it, and pickers do not.
    in_runs: bool,
}

/// The models of one provider.
pub struct Offered {
    pub provider: String,
    pub name: String,
    pub models: Vec<Model>,
    /// Whether a key alone connects it.
    takes_key: bool,
}

struct Lists {
    facts: Facts,
    offered: Vec<Offered>,
    /// Where each provider's models are in the list.
    places: HashMap<String, usize>,
}

fn read(facts: &Facts, listed: Value) -> Option<Offered> {
    let Value::Object(listed) = listed else {
        return None;
    };
    let text = |name: &str| listed.get(name)?.as_str().map(str::to_owned);
    let provider = text("provider")?;
    let needs_host = |known: &Provider| known.requires_host_configuration;
    let takes_key = !listed.contains("placeholder")
        && !listed.contains("routingFields")
        && matches!(text("auth")?.as_str(), "api-key" | "both")
        && !facts.models.get(&provider).is_some_and(needs_host);
    let models = listed.get("models")?.as_array()?.iter().map(|model| {
        let mut fields: Object = Object::new();
        for (name, value) in listed.iter().filter(|(name, _)| *name != "models") {
            fields.insert(name, value.clone());
        }
        for (name, value) in model.as_object()?.iter() {
            if !matches!(name, "hidden" | "like" | "likeInRuns") {
                fields.insert(name, value.clone());
            }
        }
        Some(Model {
            entry: Entry::new(fields),
            hidden: model.at("hidden").is_truthy(),
            like: model.at("like").as_object().cloned(),
            in_runs: model.at("likeInRuns").is_truthy(),
        })
    });
    Some(Offered {
        models: models.collect::<Option<_>>()?,
        name: text("providerName")?,
        provider,
        takes_key,
    })
}

static LISTS: LazyLock<Option<Lists>> = LazyLock::new(|| {
    let facts: Facts = serde_json::from_str(include_str!("../../generated/providers.json")).ok()?;
    let listed: Vec<Value> = parse_json(include_str!("../../generated/models.json")).ok()?;
    let offered = listed.into_iter().map(|listed| read(&facts, listed));
    let offered: Vec<_> = offered.collect::<Option<_>>()?;
    let places = offered.iter().enumerate();
    let places = places.map(|(place, of)| (of.provider.clone(), place));
    Some(Lists {
        places: places.collect(),
        facts,
        offered,
    })
});

fn facts() -> Option<&'static Facts> {
    LISTS.as_ref().map(|lists| &lists.facts)
}

pub fn provider(id: &str) -> Option<&'static Provider> {
    facts()?.models.get(id)
}

/// Every provider that something is known of.
pub fn providers() -> impl Iterator<Item = (&'static str, &'static Provider)> {
    let models = facts().map(|facts| facts.models.iter());
    let models = models.into_iter().flatten();
    models.map(|(id, known)| (id.as_str(), known))
}

pub fn computer(kind: &str) -> Option<&'static Computer> {
    facts()?.computers.get(kind)
}

/// What a computer of the kind it was stored with can do.
pub fn stored_computer(kind: &str) -> &'static Computer {
    computer(kind).unwrap_or(&UNDECLARED)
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

/// The models that only decide and that members can choose, as pickers show them.
pub fn decision_entries() -> impl Iterator<Item = Entry> {
    let models = facts().into_iter().flat_map(|facts| &facts.decision_models);
    models.filter_map(|model| match Value::from(model.catalog.clone()?) {
        Value::Object(fields) => Some(Entry::new(fields)),
        _ => None,
    })
}

pub fn agents() -> &'static [Agent] {
    facts().map_or(&[], |facts| &facts.agents)
}

/// Where the provider lists the models it has now.
pub fn list_url(provider: &str) -> Option<&'static str> {
    facts()?.lists.get(provider).map(String::as_str)
}

/// The name a provider goes by now.
pub fn canonical(provider: &str) -> &str {
    match provider {
        "azure-openai-responses" => "azure",
        provider => provider,
    }
}

/// Whether an address is one of the provider itself, rather than of something in front of it.
pub fn is_at(provider: &str, address: &str) -> bool {
    let address = trim(address).trim_end_matches('/');
    let lists = LISTS.as_ref();
    let own = lists.and_then(|lists| lists.facts.addresses.get(canonical(provider)));
    own.is_some_and(|own| own.iter().any(|own| own == address))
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
    fn named(&self) -> impl Iterator<Item = (&str, &str)> {
        let offered = self.models.iter().filter(|model| !model.hidden);
        offered.map(|model| (model.entry.id(), model.entry.label()))
    }
}

pub fn offered() -> &'static [Offered] {
    LISTS.as_ref().map_or(&[], |lists| &lists.offered)
}

fn of(provider: &str) -> Option<&'static Offered> {
    let lists = LISTS.as_ref()?;
    lists.offered.get(*lists.places.get(provider)?)
}

/// A provider an administrator can connect for everyone.
pub struct Shareable {
    pub id: &'static str,
    pub name: &'static str,
    /// The ids and names of its models; nothing for a server of the administrator's own.
    pub models: Option<Vec<(&'static str, &'static str)>>,
}

pub fn shareable_providers() -> impl Iterator<Item = Shareable> {
    let providers = offered().iter();
    let providers = providers.filter(|of| of.provider == COMPATIBLE || of.takes_key);
    let providers = providers.map(|of| Shareable {
        id: &of.provider,
        name: &of.name,
        models: (of.provider != COMPATIBLE).then(|| of.named().collect()),
    });
    providers.filter(|of| of.models.as_ref().is_none_or(|models| !models.is_empty()))
}

/// Whether an administrator can connect the model for everyone with a key alone.
pub fn shareable(provider: &str, model: &str) -> bool {
    of(provider).is_some_and(|of| of.takes_key && of.named().any(|(id, _)| id == model))
}

fn model(provider: &str, id: &str) -> Option<&'static Model> {
    let mut models = of(provider)?.models.iter();
    models.find(|model| model.entry.id() == id)
}

/// The model as the lists have it, whoever may use it.
pub fn listed(provider: &str, id: &str) -> Option<&'static Entry> {
    model(provider, id).map(|model| &model.entry)
}

/// Whether the catalog lists the model, whoever may use it.
pub fn lists(provider: &str, id: &str) -> bool {
    model(provider, id).is_some()
}

/// Whether agents cannot run the model, so that nobody new is offered it.
pub fn is_hidden(provider: &str, id: &str) -> bool {
    // OpenRouter's `:batch` models only answer its batch service.
    id.ends_with(":batch")
        || model(provider, id).is_some_and(|model| model.hidden)
        || self::provider(provider).is_some_and(|known| known.unserved.iter().any(|no| no == id))
}

/// How much thinking a listed model can be asked for, where it thinks.
pub fn thinking_levels(provider: &str, id: &str) -> Option<Vec<&'static str>> {
    let entry = listed(provider, id).filter(|entry| entry.is("reasoning"))?;
    entry.levels()
}

/// What the closest listed model says of one the lists do not hold.
pub struct Sibling {
    pub model: &'static Entry,
    like: &'static Object,
    /// Whether only a date sets the two apart, so that they can do the same.
    pub same_family: bool,
}

impl Sibling {
    pub fn get(&self, name: &str) -> &'static Value {
        self.like.get(name).unwrap_or_else(|| self.model.get(name))
    }

    /// How much thinking it can be asked for once it thinks, unless as much as most.
    pub fn levels(&self) -> Option<&'static Value> {
        let own = || {
            self.model
                .is("reasoning")
                .then(|| self.model.get("thinkingLevels"))
        };
        self.like.get("thinkingLevels").or_else(own)
    }
}

/// The id without the date it was released on.
fn family(id: &str) -> &str {
    let Some((base, end)) = id.rsplit_once('-') else {
        return id;
    };
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    if end == "latest" || digits(end) && (4..=8).contains(&end.len()) {
        return base;
    }
    // A whole date has dashes of its own.
    let date = id
        .len()
        .checked_sub(10)
        .and_then(|at| id.split_at_checked(at));
    if let Some((base, date)) = date
        && let Some(base) = base.strip_suffix('-')
        && let [year, month, day] = date.split('-').collect::<Vec<_>>()[..]
        && [year, month, day].into_iter().all(digits)
        && (year.len(), month.len()) == (4, 2)
    {
        return base;
    }
    id
}

/// The listed model an unlisted one of the provider is judged by.
pub fn sibling(provider: &str, id: &str, in_runs: bool) -> Option<Sibling> {
    if !super::entry::is_chat(id) || decision_model(provider, id).is_some() {
        return None;
    }
    let mut closest: Option<(usize, &Model, &Object)> = None;
    for model in &of(provider)?.models {
        let Some(like) = model.like.as_ref().filter(|_| in_runs || !model.in_runs) else {
            continue;
        };
        let other = model.entry.id().bytes();
        let same = id
            .bytes()
            .zip(other)
            .take_while(|(one, other)| one == other);
        let same = same.count();
        if closest.is_none_or(|(most, ..)| same > most) {
            closest = Some((same, model, like));
        }
    }
    let (_, model, like) = closest?;
    Some(Sibling {
        same_family: family(id) == family(model.entry.id()),
        model: &model.entry,
        like,
    })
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
        assert_eq!(family("a-2025-01-02"), "a");
        assert_eq!(family("a-20250102"), "a");
        assert_eq!(family("a-2025-1-02"), "a-2025-1-02");
        assert_eq!(family("a-b"), "a-b");
    }
}
