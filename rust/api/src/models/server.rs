//! What the models on a server of the member's own can do. Mirrors
//! `packages/adapters/src/models/model-settings.ts` and the parts of `endpoints/` and of
//! `packages/contracts/src/models/openai-compatible-ui.ts` that settings show.

use std::collections::{HashMap, HashSet};

use rakazo_contract::value::{Object, Value};
use rakazo_core::hosts::{
    address, is_cloud_metadata_host, is_link_local_address, is_loopback_host,
    is_non_public_address, normalize,
};
use rakazo_core::js::{is_space, trim};
use url::Url;

use super::catalog::{ANTHROPIC, thinking_levels, usable};
use super::deployment::Models;
use super::secret::{SERVER, Stored, THINKING, enabled, field, kind, texts};
use crate::config::flag;

/// A hosted service the catalog offers by name.
pub struct Preset {
    id: &'static str,
    pub name: &'static str,
    pub base_url: &'static str,
    /// Whether anyone may see its models.
    pub is_public: bool,
}

const PRESETS: [Preset; 3] = [
    Preset {
        id: "ollama-cloud",
        name: "Ollama Cloud",
        base_url: "https://ollama.com/v1",
        is_public: false,
    },
    Preset {
        id: "concentrate",
        name: "Concentrate AI",
        base_url: "https://api.concentrate.ai/v1",
        is_public: true,
    },
    Preset {
        id: "deepinfra",
        name: "DeepInfra",
        base_url: "https://api.deepinfra.com/v1/openai",
        is_public: false,
    },
];
/// What people paste after the address from a provider's documentation.
const PASTED: [&str; 5] = [
    "/chat/completions",
    "/completions",
    "/responses",
    "/models",
    "/embeddings",
];
/// The usual share of a model's most output that a request asks for, and that of one that thinks.
pub(super) const OUTPUT: f64 = 4_096.0;
const THINKING_OUTPUT: f64 = 32_768.0;

/// Whether a part of a path names a version, such as `v1` or `v1beta`.
fn is_version(part: &str) -> bool {
    let Some(rest) = part.strip_prefix('v') else {
        return false;
    };
    let word = rest.trim_start_matches(|digit: char| digit.is_ascii_digit());
    word.len() < rest.len() && word.chars().all(|letter| letter.is_ascii_lowercase())
}

/// The address a server is stored under, or why it is none.
pub fn base_url(given: &str) -> Result<String, &'static str> {
    let Ok(url) = Url::parse(trim(given)) else {
        return Err("Base URL must be an absolute HTTP(S) URL");
    };
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Base URL must use http or https");
    }
    if !url.username().is_empty() || url.password().is_some_and(|word| !word.is_empty()) {
        return Err("Base URL must not contain credentials");
    }
    let path = url.path().trim_end_matches('/');
    let pasted = PASTED.iter().find_map(|pasted| {
        let at = path.len().checked_sub(pasted.len())?;
        let (rest, end) = path.split_at_checked(at)?;
        end.eq_ignore_ascii_case(pasted).then_some(rest)
    });
    let path = pasted.unwrap_or(path);
    let version = if path.split('/').any(is_version) {
        ""
    } else {
        "/v1"
    };
    let origin = url.origin().ascii_serialization();
    Ok(format!("{origin}{path}{version}"))
}

pub fn preset(url: &str) -> Option<&'static Preset> {
    let url = base_url(url).ok()?;
    PRESETS.iter().find(|preset| preset.base_url == url)
}

/// What an operator says of the servers members connect.
#[derive(Clone, Default)]
pub struct Servers {
    /// Models that take pictures, in the operator's order.
    pub sees: Vec<String>,
    /// Hosts on the operator's own network.
    private: HashSet<String>,
    /// Whether runs may ask those.
    asks_private: bool,
    /// Whether members may connect any server on the internet.
    asks_public: bool,
    /// The hosts of offered services, which they may connect in any case.
    offered: Vec<String>,
    /// What this computer's own name leads to from inside a container.
    loopback: Option<String>,
}

const NO_PRIVATE: &str =
    "Private model endpoints need MCP_ALLOW_PRIVATE_ENDPOINT=true on the API and worker.";

impl Servers {
    pub fn from_env(
        env: &dyn Fn(&str) -> Option<String>,
        allowed: Option<&HashSet<String>>,
    ) -> Result<Self, String> {
        let list = |name: &str| -> Vec<String> {
            let list = env(name).unwrap_or_default();
            let names = list.split(',').map(trim).filter(|name| !name.is_empty());
            names.map(str::to_owned).collect()
        };
        let private = list("RAKAZO_OPENAI_COMPAT_PRIVATE_HOSTS");
        let mut sees: Vec<String> = Vec::new();
        for id in list("RAKAZO_OPENAI_COMPATIBLE_VISION_MODELS") {
            if !sees.contains(&id) {
                sees.push(id);
            }
        }
        let offered = PRESETS
            .iter()
            .filter(|preset| allowed.is_none_or(|allowed| allowed.contains(preset.id)));
        let offered = offered.filter_map(|preset| {
            let url = Url::parse(preset.base_url).ok()?;
            url.host_str().map(str::to_owned)
        });
        Ok(Self {
            sees,
            private: private.iter().map(|host| normalize(host)).collect(),
            asks_private: env("MCP_ALLOW_PRIVATE_ENDPOINT").as_deref() == Some("true"),
            asks_public: flag(env, "RAKAZO_OPENAI_COMPAT_ALLOW_PUBLIC", true)?,
            offered: offered.collect(),
            loopback: env("RAKAZO_LOOPBACK_HOST")
                .map(|host| trim(&host).to_owned())
                .filter(|host| !host.is_empty()),
        })
    }

    /// Whether this server may ask one at the address, and send it a secret where it has one.
    pub fn allows(&self, url: &str, has_secret: bool) -> bool {
        let url = base_url(url).ok().and_then(|url| Url::parse(&url).ok());
        url.is_some_and(|url| {
            self.check(&url, false).is_ok() && self.check_secret(&url, has_secret, false).is_ok()
        })
    }

    /// Refuses an address this server must not ask. One of the catalog may always be public.
    pub fn check(&self, url: &Url, is_known: bool) -> Result<(), &'static str> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err("Model server URL must use http or https");
        }
        let host = url.host_str().unwrap_or_default();
        if is_cloud_metadata_host(host) || is_link_local_address(host) {
            return Err("Base URL targets a blocked metadata or link-local host");
        }
        if self.is_private(host) {
            return if self.asks_private {
                Ok(())
            } else {
                Err(NO_PRIVATE)
            };
        }
        let plain = url.scheme() == "https" && url.port().is_none();
        let offered = plain && self.offered.iter().any(|known| known == host);
        if is_known || self.asks_public || offered {
            return Ok(());
        }
        Err("Public model endpoints are disabled on this server.")
    }

    /// Refuses to send a secret in the clear over the internet.
    pub fn check_secret(&self, url: &Url, key: bool, headers: bool) -> Result<(), &'static str> {
        let host = url.host_str().unwrap_or_default();
        if !(key || headers) || url.scheme() == "https" || self.is_private(host) {
            return Ok(());
        }
        Err(if headers {
            "OpenAI-compatible endpoints that send an API key or custom headers must use HTTPS. Use an https:// URL, or omit the API key and custom headers on a private HTTP endpoint."
        } else {
            "OpenAI-compatible endpoints that send an API key must use HTTPS. Use an https:// URL, or omit the API key on a private HTTP endpoint."
        })
    }

    /// Where a server is asked. Inside a container, the computer's own name leads to the container.
    pub fn reached(&self, url: &Url) -> Url {
        let mut url = url.clone();
        let is_own = is_loopback_host(&normalize(url.host_str().unwrap_or_default()));
        if let Some(host) = self.loopback.as_deref().filter(|_| is_own) {
            // What is no host leaves the address as it was.
            let _ = url.set_host(Some(host));
        }
        url
    }

    pub fn is_private(&self, host: &str) -> bool {
        let host = normalize(host);
        // `.local` names a machine on the local network.
        if is_loopback_host(&host) || host == "host.docker.internal" || host.ends_with(".local") {
            return true;
        }
        if is_cloud_metadata_host(&host) {
            return false;
        }
        if address(&host).is_some() {
            return is_non_public_address(&host);
        }
        self.private.contains(&host)
    }
}

/// One connection's settings for its models.
pub struct Server<'a> {
    pub models: &'a Models,
    pub stored: &'a Stored,
    /// The model it was last saved with.
    pub model: Option<&'a str>,
    /// Whether that model takes pictures, for connections from before models said so themselves.
    pub sees: bool,
}

fn is_among(ids: &[String], id: Option<&str>) -> bool {
    let id = trim(id.unwrap_or_default());
    !id.is_empty() && ids.iter().any(|known| trim(known) == id)
}

/// Whether an answer of this length leaves room for a question.
pub(super) fn leaves_room(settings: &Object) -> bool {
    let tokens = |name: &str| settings.get(name).and_then(Value::as_number);
    let limits = tokens("maxTokens").zip(tokens("contextWindow"));
    limits.is_none_or(|(output, window)| output < window)
}

fn over(defaults: &Object, settings: &Object) -> Object {
    let mut merged = defaults.clone();
    for (name, value) in settings.iter() {
        merged.insert(name, value.clone());
    }
    merged
}

fn without(object: &Object, names: &[&str]) -> Object {
    let kept = object.iter().filter(|(name, _)| !names.contains(name));
    kept.map(|(name, value)| (name, value.clone())).collect()
}

impl Server<'_> {
    /// The models the connection offers, the one it was saved with first.
    pub fn enabled(&self) -> Vec<String> {
        let listed = match kind(self.stored) {
            SERVER => enabled(self.stored).unwrap_or_default(),
            _ => Vec::new(),
        };
        let mut ids: Vec<String> = Vec::new();
        for id in self
            .model
            .into_iter()
            .chain(listed.iter().map(String::as_str))
        {
            if let Some(id) = usable(Some(id)).filter(|id| !ids.iter().any(|known| known == id)) {
                ids.push(id.to_owned());
            }
        }
        ids
    }

    /// Whether the catalog knows what the model does. Of a server's own it only knows the
    /// stand-in for a script.
    fn is_known(&self, id: &str) -> bool {
        trim(id) == "scripted" && self.models.knows_scripted
    }

    fn listed(&self, id: &str) -> &Value {
        field(self.stored, "listedModels").at(id)
    }

    /// What was saved for the model, or else for the whole connection.
    fn saved(&self, id: &str) -> Object {
        if let Some(own) = field(self.stored, "models").at(trim(id)).as_object() {
            return own.clone();
        }
        let mut settings = Object::new();
        for name in ["maxTokens", "contextWindow", "reasoning"] {
            let value = field(self.stored, name);
            if !value.is_undefined() {
                settings.insert(name, value.clone());
            }
        }
        let sees = match texts(field(self.stored, "visionModelIds")) {
            Some(ids) => is_among(&ids, Some(id)),
            None => self.sees && self.model.is_some_and(|model| trim(model) == trim(id)),
        };
        if sees {
            settings.insert("images", true);
        }
        let images = field(self.stored, "maxImagesPerPrompt");
        if !images.is_undefined() {
            settings.insert("maxImagesPerPrompt", images.clone());
        }
        settings
    }

    /// What the server's list says of a model, or else what most models can do. Small models at
    /// home often take no pictures and do not think.
    fn defaults(&self, id: &str) -> Object {
        let listed = self.listed(trim(id)).as_object().cloned();
        let listed = without(
            &listed.unwrap_or_default(),
            &["displayName", "thinkingLevels"],
        );
        let url = field(self.stored, "baseUrl").as_str().unwrap_or_default();
        let url = Url::parse(url).ok();
        let host = url.as_ref().map(|url| url.host_str().unwrap_or_default());
        if host.is_some_and(|host| self.models.servers.is_private(host)) {
            return listed;
        }
        let usual = Object::from_iter([("images", true), ("reasoning", true)]);
        over(&usual, &listed)
    }

    /// What a model runs with: its own settings, and for what they leave out its defaults.
    pub fn settings(&self, id: &str) -> Object {
        let saved = self.saved(id);
        if self.is_known(id) {
            return without(&saved, &["images", "reasoning", "thinkingLevel"]);
        }
        let defaults = self.defaults(id);
        let mut merged = over(&defaults, &saved);
        if !leaves_room(&merged) {
            let defaults = without(&defaults, &["maxTokens", "contextWindow"]);
            merged = over(&defaults, &saved);
        }
        // The list names the most a model answers; a request asks for the usual share of it.
        let most = merged.get("maxTokens").and_then(Value::as_number);
        if let (None, Some(most)) = (saved.get("maxTokens"), most) {
            let thinks = merged.get("reasoning").is_some_and(Value::is_truthy);
            let usual = if thinks { THINKING_OUTPUT } else { OUTPUT };
            merged.insert("maxTokens", most.min(usual));
        }
        merged
    }

    /// The settings of each model that the catalog does not know.
    pub fn model_defaults(&self) -> Object {
        let models = self.enabled().into_iter().filter(|id| !self.is_known(id));
        let models = models.map(|id| {
            let settings = self.settings(&id);
            (id, settings)
        });
        models
            .filter(|(_, settings)| !settings.is_empty())
            .collect()
    }

    fn speaks_anthropic(&self) -> bool {
        field(self.stored, "apiProtocol").as_str() == Some("anthropic-messages")
    }

    /// How much thinking the server's list says a model can be asked for.
    pub fn listed_levels(&self, id: &str) -> Option<&Value> {
        let levels = self.listed(id).at("thinkingLevels");
        let some = levels.as_array().is_some_and(|levels| !levels.is_empty());
        (some && !self.speaks_anthropic()).then_some(levels)
    }

    /// How much thinking a model can be asked for.
    pub fn levels(&self, id: &str) -> Vec<&'static str> {
        let settings = self.settings(id);
        if !settings.get("reasoning").is_some_and(Value::is_truthy) {
            return vec!["off"];
        }
        let known = |known: &dyn Fn(&str) -> bool| {
            let levels = THINKING.into_iter().filter(|level| known(level));
            levels.collect::<Vec<_>>()
        };
        if self.speaks_anthropic() {
            let levels = thinking_levels(ANTHROPIC, id);
            return known(&|level| match levels {
                Some(ref levels) => levels.contains(&level),
                None => !matches!(level, "xhigh" | "max"),
            });
        }
        let Some(levels) = self.listed_levels(id).and_then(Value::as_array) else {
            return THINKING.to_vec();
        };
        known(&|level| levels.iter().any(|known| known.as_str() == Some(level)))
    }

    /// The models that take pictures.
    pub fn seeing(&self, enabled: &[String]) -> Vec<String> {
        let sees = |id: &&String| match self.settings(id).get("images") {
            Some(sees) if !sees.is_nullish() => sees.is_truthy(),
            _ => self.models.servers.sees.contains(*id),
        };
        enabled.iter().filter(sees).cloned().collect()
    }

    /// Whether the model it was saved with takes pictures.
    pub fn default_sees(&self) -> bool {
        match texts(field(self.stored, "visionModelIds")) {
            Some(ids) => is_among(&ids, self.model),
            None => self.sees,
        }
    }

    /// The names the server gives its models.
    pub fn names(&self, enabled: &[String]) -> Object {
        let named = enabled.iter().filter_map(|id| {
            let name = self.listed(id).at("displayName");
            name.is_truthy().then(|| (id.as_str(), name.clone()))
        });
        named.collect()
    }
}

/// A name as a menu shows it.
fn visible(name: &str) -> String {
    let words = trim(name).split(is_space).filter(|word| !word.is_empty());
    words.collect::<Vec<_>>().join(" ")
}

/// The same names, with the id behind each that another model also goes by.
pub fn distinct(ids: &[String], names: &Object) -> Object {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for id in ids {
        let name = names.get(id).and_then(Value::as_str);
        let name = name.filter(|name| !name.is_empty()).unwrap_or(id);
        *counts.entry(visible(name)).or_default() += 1;
    }
    let mut taken: HashSet<String> = counts.keys().cloned().collect();
    let mut next: HashMap<String, usize> = HashMap::new();
    let mut distinct = Object::new();
    for (id, name) in names.iter() {
        let name = name.as_str().unwrap_or_default();
        if counts.get(&visible(name)).is_none_or(|count| *count < 2) {
            distinct.insert(id, name);
            continue;
        }
        let base = format!("{name} ({id})");
        let key = visible(&base);
        if taken.insert(key.clone()) {
            distinct.insert(id, base);
            continue;
        }
        let number = next.entry(key).or_insert(2);
        let numbered = loop {
            let numbered = format!("{base} ({number})");
            *number += 1;
            if taken.insert(visible(&numbered)) {
                break numbered;
            }
        };
        distinct.insert(id, numbered);
    }
    distinct
}
