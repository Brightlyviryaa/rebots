//! A model as pickers show it, and the catalog of those this server offers. Mirrors
//! `packages/adapters/src/runtime/pi/models/{pi-models,pi-live-model,pi-local-provider}.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{is_space, parse_number, safe_integer, trim};
use regress::Regex;
use serde::Deserialize;
use url::Url;

use super::catalog::{self, COMPATIBLE, LOCAL, OPENROUTER, canonical, sibling};
use super::deployment::given;
use super::secret::THINKING;
use crate::models::server::Servers;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The room most models have for a conversation, in tokens.
pub(super) const WINDOW: f64 = 262_144.0;
/// The most a model that nothing is known of is asked to answer.
const OUTPUT: f64 = 32_768.0;
/// How much thinking most models can be asked for.
const USUAL: [&str; 5] = ["off", "minimal", "low", "medium", "high"];

/// Services often list what makes sound, pictures or vectors beside what chats.
static OTHERS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let words = r"(embed|(?:^|[-/_])tts(?:[-/_]|$)|prompt[-_]guard|llama[-_]guard|\borpheus\b|whisper|transcrib|audio|realtime|dall-e|gpt-image|imagen|moderation|rerank|stable-diffusion|\bflux\b|image|text-to-speech|speech-to-text|\bsora\b|\bveo\b|video|\bocr\b|davinci|babbage|turbo-instruct|computer-use)";
    Regex::with_flags(words, "i").ok()
});

/// Whether an id a provider lists can name a model that chats.
pub fn is_chat(id: &str) -> bool {
    let is_name = (1..=1024).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_graphic());
    let others = OTHERS.as_ref();
    is_name && others.is_some_and(|others| others.find(id).is_none())
}

/// A model as pickers show it. Copies share its fields until one changes.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry(Arc<Object>);

impl Entry {
    pub fn new(fields: Object) -> Self {
        Self(Arc::new(fields))
    }

    pub fn get(&self, name: &str) -> &Value {
        self.0.get(name).unwrap_or(&Value::Undefined)
    }

    pub fn set(&mut self, name: &str, value: impl Into<Value>) {
        Arc::make_mut(&mut self.0).insert(name, value);
    }

    fn text(&self, name: &str) -> &str {
        self.get(name).as_str().unwrap_or_default()
    }

    pub fn provider(&self) -> &str {
        self.text("provider")
    }

    pub fn id(&self) -> &str {
        self.text("id")
    }

    pub fn label(&self) -> &str {
        self.text("label")
    }

    pub fn is(&self, name: &str) -> bool {
        self.get(name).is_truthy()
    }

    /// Whether it only decides instead of chatting.
    pub fn decides(&self) -> bool {
        self.text("protocol") == "decisions"
    }

    /// Whether it takes pictures, where the catalog says.
    pub fn sees(&self) -> Option<bool> {
        let images = self.get("images");
        (!images.is_undefined()).then(|| images.is_truthy())
    }

    pub fn levels(&self) -> Option<Vec<&str>> {
        let levels = self.get("thinkingLevels").as_array()?;
        Some(levels.iter().filter_map(Value::as_str).collect())
    }

    /// The key of a model among saved choices.
    pub fn key(&self) -> String {
        key(self.provider(), self.id())
    }

    pub fn into_value(self) -> Value {
        Arc::unwrap_or_clone(self.0).into()
    }
}

pub fn key(provider: &str, id: &str) -> String {
    format!("{provider}:{id}")
}

/// What a member says a model can do, where they do.
#[derive(Default)]
pub struct Said {
    pub images: Option<bool>,
    pub reasoning: Option<bool>,
}

/// The models this server offers, in the order of the pickers.
#[derive(Default)]
pub struct Catalog {
    entries: Vec<Entry>,
    /// Where each provider's models are.
    places: HashMap<String, HashMap<String, usize>>,
    /// The first model of each provider.
    first: HashMap<String, usize>,
    /// The models on the operator's own machine, whether offered or not, by whether they see.
    local: HashMap<String, bool>,
    /// What stands in for a script.
    scripted: String,
}

/// A model on the operator's own machine.
pub struct Local {
    pub id: String,
    name: String,
}

/// The models an operator serves on their own machine, in their order.
pub fn local_models(env: Env) -> Result<Vec<Local>, String> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Named {
        id: String,
        name: Option<String>,
    }
    let Some(list) = given(env, "RAKAZO_LOCAL_MODELS") else {
        return Ok(Vec::new());
    };
    let whole = |text: &str| Some(trim(text).to_owned()).filter(|text| !text.is_empty());
    let local = |id: &str, name: Option<&str>| {
        let id = whole(id)?;
        let name = name.and_then(whole).unwrap_or_else(|| id.clone());
        Some(Local { id, name })
    };
    if !list.starts_with('[') {
        return Ok(list.split(',').filter_map(|id| local(id, None)).collect());
    }
    let named: Option<Vec<Named>> = serde_json::from_str(&list).ok();
    let models = named.and_then(|named| {
        let models = named.iter();
        models.map(|of| local(&of.id, of.name.as_deref())).collect()
    });
    models.ok_or_else(|| {
        "RAKAZO_LOCAL_MODELS expects a JSON array of models with an id and optional name".into()
    })
}

fn tokens(env: Env, name: &str, fallback: f64) -> Result<f64, String> {
    let Some(raw) = given(env, name) else {
        return Ok(fallback);
    };
    let number = parse_number(&raw).filter(|number| safe_integer(*number).is_some());
    number
        .filter(|number| *number > 0.0)
        .ok_or_else(|| format!("{name} must be a positive integer, received \"{raw}\""))
}

/// Refuses an address of the operator's own server that nothing could be asked at.
fn check_local_url(env: Env) -> Result<(), String> {
    let Some(url) = given(env, "RAKAZO_LOCAL_MODELS_URL") else {
        return Ok(());
    };
    let url = Url::parse(&url).ok();
    let url = url.filter(|url| matches!(url.scheme(), "http" | "https"));
    let Some(url) = url else {
        return Err("RAKAZO_LOCAL_MODELS_URL must be an absolute HTTP(S) URL".into());
    };
    if url.username().is_empty() && url.password().is_none_or(str::is_empty) {
        return Ok(());
    }
    Err("RAKAZO_LOCAL_MODELS_URL must not contain credentials; set RAKAZO_LOCAL_MODELS_API_KEY instead".into())
}

fn local_entries(env: Env, models: &[Local]) -> Result<Vec<Entry>, String> {
    if models.is_empty() {
        return Ok(Vec::new());
    }
    check_local_url(env)?;
    let window = tokens(env, "RAKAZO_LOCAL_CONTEXT_WINDOW", 32_768.0)?;
    let output = tokens(env, "RAKAZO_LOCAL_MAX_TOKENS", 4_096.0)?;
    let named = |name: &str| -> HashSet<String> {
        let list = env(name).unwrap_or_default();
        list.split(',').map(|id| trim(id).to_owned()).collect()
    };
    let sees = named("RAKAZO_LOCAL_VISION_MODELS");
    let thinks = named("RAKAZO_LOCAL_REASONING_MODELS");
    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    let billing =
        "Runs on infrastructure configured by the server operator. No model charges from Rakazo.";
    let entries = models.iter().map(|Local { id, name }| {
        let thinks = thinks.contains(id);
        let levels = if thinks { &THINKING[..] } else { &["off"] };
        Entry::new(Object::from_iter([
            ("provider", Value::from(LOCAL)),
            ("providerName", "Local (Ollama / LM Studio)".into()),
            ("id", id.as_str().into()),
            ("recommended", false.into()),
            ("label", label(id, name, &ids).into()),
            ("billing", billing.into()),
            ("auth", "api-key".into()),
            ("subscription", false.into()),
            ("reasoning", thinks.into()),
            ("thinkingLevels", levels.to_vec().into()),
            ("images", sees.contains(id).into()),
            ("contextWindow", window.into()),
            ("maxTokens", output.into()),
        ]))
    });
    Ok(entries.collect())
}

/// The model an operator named that no list has.
fn named_entry(id: &str) -> Entry {
    let mut entry = Object::from_iter([
        ("provider", Value::from(OPENROUTER)),
        ("providerName", "OpenRouter".into()),
        ("id", id.into()),
        ("label", label(id, id, &[]).into()),
        (
            "billing",
            format!("Configured via PI_DEFAULT_MODEL ({id}).").into(),
        ),
        ("auth", "api-key".into()),
        ("subscription", false.into()),
        ("reasoning", true.into()),
        ("thinkingLevels", USUAL.to_vec().into()),
        ("contextWindow", WINDOW.into()),
        ("live", true.into()),
    ]);
    let listed = catalog::offered()
        .iter()
        .find(|of| of.provider == OPENROUTER);
    let first = listed.and_then(|of| of.models.first());
    if first.is_some_and(|model| model.entry.is("dataRetentionControl")) {
        entry.insert("dataRetentionControl", true);
    }
    Entry::new(entry)
}

/// What an operator's settings add to the lists, and what they leave out.
pub struct Offering<'a> {
    pub allowed: Option<&'a HashSet<String>>,
    pub local: &'a [Local],
    pub servers: &'a Servers,
    /// The model an operator named that no list has.
    pub named: Option<&'a str>,
    pub scripted: String,
}

impl Catalog {
    /// The name people know a provider of these models by.
    pub fn provider_name(&self, provider: &str) -> Option<&str> {
        let first = self.entries.get(*self.first.get(provider)?)?;
        first.get("providerName").as_str()
    }

    pub fn from_env(env: Env, offering: &Offering) -> Result<Self, String> {
        let local = local_entries(env, offering.local)?;
        let known = local.iter();
        let known = known.map(|entry| (entry.id().to_owned(), entry.sees() == Some(true)));
        let known = known.collect();
        let mut entries: Vec<Entry> = offering.named.map(named_entry).into_iter().collect();
        for of in catalog::offered() {
            let listed = of.models.iter().map(|model| model.entry.clone());
            if of.provider != COMPATIBLE {
                entries.extend(listed);
                continue;
            }
            entries.extend(local.iter().cloned());
            let custom: Vec<Entry> = listed.collect();
            let model = custom.first().cloned();
            entries.extend(custom.iter().cloned());
            // Models an operator says take pictures are known by name, though not who serves them.
            let ids = offering.servers.sees.iter();
            let ids = ids.filter(|id| custom.iter().all(|entry| entry.id() != *id));
            let ids: Vec<&str> = ids.map(String::as_str).collect();
            for id in &ids {
                let mut entry = model.clone().ok_or("The model lists cannot be read")?;
                entry.set("id", *id);
                entry.set("label", label(id, id, &ids));
                entries.push(entry);
            }
        }
        if let Some(allowed) = offering.allowed {
            entries.retain(|entry| allowed.contains(entry.provider()));
            for entry in &mut entries {
                let Some(presets) = entry.get("endpointPresets").as_array() else {
                    continue;
                };
                let kept = presets.iter().filter(|preset| {
                    let id = preset.at("id").as_str();
                    id.is_some_and(|id| allowed.contains(id))
                });
                let kept: Vec<Value> = kept.cloned().collect();
                entry.set("endpointPresets", kept);
            }
        }
        Ok(Self::of(entries, known, offering.scripted.clone()))
    }

    fn of(entries: Vec<Entry>, local: HashMap<String, bool>, scripted: String) -> Self {
        let mut places: HashMap<String, HashMap<String, usize>> = HashMap::new();
        let mut first = HashMap::new();
        for (place, entry) in entries.iter().enumerate() {
            let provider = entry.provider().to_owned();
            first.entry(provider.clone()).or_insert(place);
            let ids = places.entry(provider).or_default();
            ids.entry(entry.id().to_owned()).or_insert(place);
        }
        Self {
            entries,
            places,
            first,
            local,
            scripted,
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn get(&self, provider: &str, id: &str) -> Option<&Entry> {
        let place = self.places.get(canonical(provider))?.get(id)?;
        self.entries.get(*place)
    }

    /// Whether a member may choose the model without anyone asking its provider.
    pub fn has(&self, provider: &str, id: &str) -> bool {
        provider == "scripted" && id == "scripted" || self.get(provider, id).is_some()
    }

    /// Whether what a provider lists can be believed: a list that lacks most models it is known
    /// to have is of something else.
    pub fn trusts(&self, provider: &str, ids: &HashSet<&str>) -> bool {
        let known = self.places.get(provider);
        let known = known.map(HashMap::keys).into_iter().flatten();
        let (all, listed) = known.fold((0, 0), |(all, listed), id| {
            (all + 1, listed + usize::from(ids.contains(id.as_str())))
        });
        !ids.is_empty() && listed >= usize::div_ceil(all, 4)
    }

    /// A model the catalog does not have, by what the closest one says. A name proves that two
    /// models can do the same only where a date is all that sets them apart.
    pub fn live(&self, provider: &str, id: &str, said: &Said) -> Option<Entry> {
        let provider = canonical(provider);
        let first = self.entries.get(*self.first.get(provider)?)?;
        let sibling = sibling(provider, id, false)?;
        let same = sibling.same_family;
        let output = sibling.get("maxTokens").as_number().unwrap_or(OUTPUT);
        let reasoning = same && sibling.get("reasoning").is_truthy();
        let mut entry = first.clone();
        let known = catalog::provider(provider);
        let recommended = known.and_then(|known| known.recommended.as_deref()) == Some(id);
        entry.set("id", id);
        entry.set("recommended", recommended);
        entry.set("label", label(id, id, &[]));
        entry.set("live", true);
        entry.set("reasoning", said.reasoning.unwrap_or(reasoning));
        if said.reasoning == Some(true) {
            let levels = sibling.levels().cloned();
            entry.set(
                "thinkingLevels",
                levels.unwrap_or_else(|| USUAL.to_vec().into()),
            );
        } else {
            entry.set("thinkingLevels", vec!["off"]);
        }
        let sees = same && sibling.get("images").is_truthy();
        entry.set("images", said.images.unwrap_or(sees));
        if same {
            entry.set("contextWindow", sibling.get("contextWindow").clone());
            entry.set("maxTokens", output);
        } else {
            entry.set("contextWindow", WINDOW);
            entry.set("maxTokens", output.min(OUTPUT));
        }
        Some(entry)
    }

    /// Whether a model runs know takes pictures.
    fn registered(&self, provider: &str, id: &str) -> Option<bool> {
        if provider == LOCAL {
            return self.local.get(id).copied();
        }
        if provider == catalog::CLAUDE_CODE {
            let card = self.registered(catalog::ANTHROPIC, id);
            return Some(card.unwrap_or(true));
        }
        let agent = catalog::agents().iter().find(|agent| agent.id == provider);
        if let Some(agent) = agent {
            // One that names models with their provider runs some the catalog knows.
            let known = id
                .split_once('/')
                .filter(|(provider, _)| !provider.is_empty());
            let known = known.and_then(|(provider, id)| match provider {
                COMPATIBLE => None,
                provider => catalog::listed(provider, id)?.sees(),
            });
            return Some(agent.images && known.unwrap_or(true));
        }
        catalog::listed(provider, id)?.sees()
    }

    /// The model that runs under this name.
    fn runs<'a>(&'a self, provider: &'a str, id: &'a str) -> (&'a str, &'a str) {
        let (provider, id) = (canonical(trim(provider)), trim(id));
        if provider == "scripted" || id == "scripted" {
            return (OPENROUTER, &self.scripted);
        }
        (provider, id)
    }

    /// Whether the catalog says what the model can do, so that no setting has to.
    pub fn knows(&self, provider: &str, id: &str) -> bool {
        let (provider, id) = self.runs(provider, id);
        let named = !provider.is_empty() && !id.is_empty() && provider != COMPATIBLE;
        named && self.registered(provider, id).is_some()
    }

    /// Whether the model takes pictures. `said` is a setting for models the catalog does not know,
    /// and for a ChatGPT plan what the account's own list says.
    pub fn sees(&self, servers: &Servers, provider: &str, id: &str, said: Option<bool>) -> bool {
        let (provider, id) = self.runs(provider, id);
        if provider.is_empty() || id.is_empty() {
            return false;
        }
        if provider == COMPATIBLE {
            return said.unwrap_or_else(|| servers.sees.iter().any(|known| known == id));
        }
        if let Some(known) = self.registered(provider, id) {
            return said.filter(|_| provider == catalog::CODEX).unwrap_or(known);
        }
        let routed = || catalog::listed(OPENROUTER, id)?.sees();
        let close = || {
            let sibling = sibling(provider, id, true)?;
            Some(sibling.same_family && sibling.get("images").is_truthy())
        };
        said.or_else(routed).or_else(close).unwrap_or_default()
    }
}

/// Where the word that marks a name as moving starts, with the marks before it.
fn marker(name: &str) -> Option<usize> {
    // A trailing "latest" says that the model changes, not that it is the newest.
    static LATEST: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::with_flags(r"\blatest\b\s*(?:\)\s*)?(?:\([^)]*\)\s*)?$", "i").ok());
    let found = LATEST.as_ref()?.find(name)?.start();
    let joins = |letter: char| is_space(letter) || matches!(letter, '(' | '/' | '-');
    Some(name.get(..found)?.trim_end_matches(joins).len())
}

/// The date a name ends in, and what comes before it.
fn dated(name: &str) -> Option<(&str, &str)> {
    let name = name.trim_end_matches(is_space);
    let rest = name.trim_end_matches(|letter: char| letter.is_ascii_digit());
    let date = name.get(rest.len()..)?;
    let base = rest.trim_end_matches(is_space);
    let whole = matches!(date.len(), 4 | 6 | 8) && !base.is_empty() && base.len() < rest.len();
    whole.then_some((base, date))
}

/// Whether the id itself holds the date as a number of its own.
fn holds(id: &str, date: &str) -> bool {
    let is_digit = |letter: Option<char>| letter.is_some_and(|letter| letter.is_ascii_digit());
    let starts = id.char_indices().map(|(at, _)| at);
    starts
        .filter_map(|at| id.split_at_checked(at))
        .any(|(before, rest)| {
            let after = rest.strip_prefix(date);
            after.is_some_and(|after| {
                !is_digit(before.chars().last()) && !is_digit(after.chars().next())
            })
        })
}

/// Whether the provider can put a newer model behind the id.
fn moves(id: &str, all: &[&str]) -> bool {
    let lower = id.to_lowercase();
    let is_date = |rest: &str| {
        (4..=8).contains(&rest.len()) && rest.bytes().all(|byte| byte.is_ascii_digit())
    };
    let dated = |other: &&str| {
        let rest = other
            .strip_prefix(id)
            .and_then(|rest| rest.strip_prefix('-'));
        rest.is_some_and(is_date)
    };
    lower.ends_with("-latest") || lower.ends_with("/latest") || all.iter().any(dated)
}

/// The name a model goes by. `all` are the ids its provider has.
pub fn label(id: &str, name: &str, all: &[&str]) -> String {
    if let Some(end) = marker(name) {
        return match trim(name.get(..end).unwrap_or_default()) {
            "" => name.into(),
            base if moves(id, all) => format!("{base} (auto-updates)"),
            base => base.into(),
        };
    }
    let stale = dated(name).filter(|(_, date)| !holds(id, date) && !moves(id, all));
    stale.map_or(name, |(base, _)| base).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_says_whether_its_model_moves() {
        assert_eq!(
            label("m-latest", "M Large (latest)", &[]),
            "M Large (auto-updates)"
        );
        assert_eq!(label("m", "M Large Latest (M 3)", &[]), "M Large");
        assert_eq!(label("m", "M (latest)", &["m-2508"]), "M (auto-updates)");
        assert_eq!(label("m", "M Flash 1017 ", &[]), "M Flash");
        assert_eq!(label("m-1017", "M Flash 1017", &[]), "M Flash 1017");
        assert_eq!(label("m", "M Flash 1017", &["m-1017"]), "M Flash 1017");
        assert_eq!(label("latest", "latest", &[]), "latest");
    }

    #[test]
    fn only_what_chats_is_offered() {
        for id in ["gpt-6", "a/b:free", "imagine"] {
            assert!(is_chat(id), "{id}");
        }
        for id in [
            "",
            "a b",
            "x-tts-1",
            "whisper-3",
            "gpt-image-2",
            "Text-Embedding",
        ] {
            assert!(!is_chat(id), "{id}");
        }
    }
}
