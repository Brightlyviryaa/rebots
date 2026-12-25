//! What model providers say themselves: which models a key or an account has now. Mirrors
//! `packages/adapters/src/runtime/pi/models/{pi-live-catalog,pi-codex-catalog}.ts` and the listing
//! half of `pi-openai-compatible-provider.ts`.

use std::sync::Arc;
use std::time::Duration;

use http::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderName, HeaderValue, USER_AGENT};
use http::{Request, Uri};
use rakazo_contract::value::Value;
use rakazo_core::body::{Body, empty};
use rakazo_core::egress::{Proxies, public_models};
use rakazo_core::failure::Failure;
use rakazo_core::fetch::{self, Answered, fetch};
use rakazo_core::js::{length, parse_json, trim};
use rakazo_core::upstream::{HttpClient, Trust, client};

use super::catalog::{list_url, provider as known};
use super::live::{Asked, Cache, Times};
use super::media::Lists;
use super::refresh::Renewals;
use super::secret::THINKING;
use crate::auth::audit::{self, Caller};
use crate::auth::session::Actor;
use crate::rpc::{Call, Services};

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);
/// How long a reader waits for the first list.
const WAIT: Duration = Duration::from_millis(1_500);
const LISTS: Times = Times {
    fresh: Duration::from_secs(6 * 60 * 60),
    failed: Duration::from_secs(10 * 60),
    wait: WAIT,
    deadline: Duration::from_secs(5),
    stale: Duration::from_secs(24 * 60 * 60),
};
const ACCOUNTS: Times = Times {
    fresh: Duration::from_secs(15 * 60),
    failed: MINUTE,
    wait: WAIT,
    deadline: Duration::from_secs(22),
    stale: Duration::from_secs(4 * HOUR.as_secs()),
};

const KEY_REFUSED: &str = "API key was rejected by the provider.";
const NOT_A_KEY: &str = "Google API key authentication failed. Copy the full key from Google AI Studio, or create a new key there.";
const BY_HAND: &str = "You can still Connect with an explicit model id.";
const TOO_MANY: &str = "Model server returned too many or overly long model ids";
const KEY_CHECK: Duration = Duration::from_secs(30);
const LISTING: Duration = Duration::from_secs(5);
const LIST_BYTES: usize = 8 * 1024 * 1024;
const LIST_IDS: usize = 8_000;
const ID_LENGTH: usize = 256;

/// Which version of the Codex app an account is asked as, so that answers do not change by
/// themselves.
const ACCOUNT_URL: &str = "https://chatgpt.com/backend-api/codex/models?client_version=0.177.1";
const ACCOUNT_LIMIT: Duration = Duration::from_secs(12);
const ACCOUNT_BYTES: usize = 1024 * 1024;
const ACCOUNT_MODELS: usize = 128;
const WORDS: usize = 32;
const EFFORTS: usize = 16;

/// A model an account can call, as its provider describes it.
#[derive(Clone, Debug, PartialEq)]
pub struct OfAccount {
    pub id: String,
    /// How much it can be asked to think, in the provider's words.
    pub efforts: Vec<String>,
    pub window: Option<f64>,
    /// Whether it takes pictures, where the provider says.
    pub images: Option<bool>,
}

impl OfAccount {
    /// The amounts of thinking that Rakazo knows too.
    pub fn levels(&self) -> Vec<&str> {
        let mut levels: Vec<&str> = Vec::new();
        for effort in self.efforts.iter().map(String::as_str) {
            if THINKING.contains(&effort) && !levels.contains(&effort) {
                levels.push(effort);
            }
        }
        levels
    }
}

/// Who a provider is asked for. Goes on when the request it came with has its answer.
#[derive(Clone)]
pub struct Asker {
    pub services: Arc<Services>,
    pub actor: Actor,
    pub caller: Caller,
}

impl Asker {
    pub fn of(call: &Call) -> Self {
        Self {
            services: call.services.clone(),
            actor: call.actor.clone(),
            caller: call.caller.clone(),
        }
    }
}

/// Asks model providers, and keeps what they list.
pub struct Outside {
    /// Asks a fixed address of a provider.
    pub plain: HttpClient,
    /// Asks a server that must not be on this server's own network.
    servers: HttpClient,
    /// Whether an operator lets this server ask for lists at all.
    pub lists: bool,
    pub by_key: Cache<String>,
    pub by_account: Cache<OfAccount>,
    /// The models that make pictures and videos.
    pub media: Lists,
    pub renewals: Renewals,
}

impl Outside {
    pub fn from_env(env: Env) -> Result<Self, String> {
        let (trust, _) = Trust::from_env(env).map_err(|error| error.to_string())?;
        let given = env("RAKAZO_LIVE_MODEL_CATALOG").unwrap_or_default();
        let lists = match trim(&given).to_lowercase().as_str() {
            "" | "on" | "true" | "1" | "yes" => true,
            "off" | "false" | "0" | "no" => false,
            _ => return Err("RAKAZO_LIVE_MODEL_CATALOG must be on or off".into()),
        };
        Ok(Self {
            plain: client(trust.connector(Proxies::of_node(env)?, None)),
            servers: client(trust.connector(Proxies::from_env(env)?, Some(public_models))),
            lists,
            by_key: Cache::new(LISTS),
            by_account: Cache::new(ACCOUNTS),
            media: Lists::default(),
            renewals: Renewals::default(),
        })
    }
}

pub fn header(name: &str, value: &str) -> Result<(HeaderName, HeaderValue), Failure> {
    let name = HeaderName::try_from(name).map_err(|error| Failure::of(&error))?;
    let mut value = HeaderValue::from_str(value).map_err(|error| Failure::of(&error))?;
    value.set_sensitive(true);
    Ok((name, value))
}

pub fn request(url: &str, headers: HeaderMap, body: Body) -> Result<Request<Body>, Failure> {
    let mut request = Request::new(body);
    *request.uri_mut() = url.parse::<Uri>().map_err(|error| Failure::of(&error))?;
    *request.headers_mut() = headers;
    let agent = HeaderValue::from_static("node");
    request.headers_mut().insert(USER_AGENT, agent);
    let any = HeaderValue::from_static("*/*");
    request.headers_mut().entry(ACCEPT).or_insert(any);
    Ok(request)
}

/// Asks once, without following where an answer points. A host that must not be asked leaves an
/// entry in the record of security events.
pub async fn ask(
    asker: &Asker,
    client: &HttpClient,
    request: Request<Body>,
    limit: Duration,
    max_bytes: usize,
) -> Result<Answered, Failure> {
    let answer = fetch(client, request, limit, max_bytes).await;
    match answer {
        Err(failure) if failure.is(fetch::REFUSED) => {
            let Asker {
                services,
                actor,
                caller,
            } = asker;
            audit::egress_refused(services, actor, caller, &failure).await;
            Err(failure)
        }
        Ok(answer) if answer.status.is_redirection() => Err(Failure::new("fetch failed")),
        answer => answer,
    }
}

pub fn json(body: &[u8]) -> Option<Value> {
    parse_json(&String::from_utf8_lossy(body)).ok()
}

/// Whether the provider says that the key is none, as a message for its member. What cannot be
/// asked says nothing.
async fn refused_key(asker: &Asker, provider: &str, key: &str) -> Option<&'static str> {
    let check = known(provider)?.key_check.as_ref()?;
    let mut headers = HeaderMap::new();
    for (name, start) in &check.headers {
        let (name, value) = header(name, &format!("{start}{key}")).ok()?;
        headers.insert(name, value);
    }
    let request = request(&check.url, headers, empty()).ok()?;
    let client = &asker.services.outside.plain;
    let answer = ask(asker, client, request, KEY_CHECK, 4_096).await.ok()?;
    let gives = |reason: &str| {
        let body = answer.body.as_ref().ok().and_then(|body| json(body));
        let details = body.map(|body| body.at("error").at("details").clone());
        let details = details.as_ref().and_then(Value::as_array);
        details.is_some_and(|details| {
            let mut reasons = details.iter().map(|detail| detail.at("reason").as_str());
            reasons.any(|given| given == Some(reason))
        })
    };
    let google = provider == "google";
    match answer.status.as_u16() {
        401 if google && gives("ACCESS_TOKEN_TYPE_UNSUPPORTED") => Some(NOT_A_KEY),
        400 if google && gives("API_KEY_INVALID") => Some(KEY_REFUSED),
        401 | 403 => Some(KEY_REFUSED),
        _ => None,
    }
}

/// The ids in a provider's list of models.
fn listed_ids(body: &Value) -> Result<Vec<String>, String> {
    let lists = [body.at("data"), body.at("models")];
    let Some(models) = lists.into_iter().find_map(Value::as_array) else {
        let lacks = "Model server response did not include a models list.";
        return Err(format!("{lacks} {BY_HAND}"));
    };
    let ids = models.iter().filter_map(|model| model.at("id").as_str());
    let ids: Vec<String> = ids
        .map(|id| trim(id).to_owned())
        .filter(|id| !id.is_empty())
        .collect();
    if ids.len() > LIST_IDS || ids.iter().any(|id| length(id) > ID_LENGTH) {
        return Err(TOO_MANY.into());
    }
    Ok(ids)
}

/// The models a provider of the catalog lists for a key, or what to tell the member who gave it.
pub async fn models_of(asker: &Asker, provider: &str, key: &str) -> Result<Vec<String>, String> {
    let Some(url) = list_url(provider) else {
        return Err("This provider cannot be tested without saving.".into());
    };
    let key = trim(key);
    if let Some(refused) = refused_key(asker, provider, key).await {
        return Err(refused.into());
    }
    let failed = |failure: Failure| failure.message;
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    if !key.is_empty() {
        let (name, value) =
            header(AUTHORIZATION.as_str(), &format!("Bearer {key}")).map_err(failed)?;
        headers.insert(name, value);
    }
    let request = request(&format!("{url}/models"), headers, empty()).map_err(failed)?;
    let client = &asker.services.outside.servers;
    let answer = ask(asker, client, request, LISTING, LIST_BYTES).await;
    let answer = answer.map_err(failed)?;
    if !answer.status.is_success() {
        let status = answer.status.as_u16();
        return Err(format!("Model server returned {status}. {BY_HAND}"));
    }
    let body = answer.body.map_err(failed)?;
    let body =
        json(&body).ok_or_else(|| format!("Model server returned invalid JSON. {BY_HAND}"))?;
    listed_ids(&body)
}

/// Asks for a key's list and keeps it only when it is one of this provider's models.
pub async fn by_key(asker: &Asker, provider: &str, key: &str) -> Asked<String> {
    let Ok(ids) = models_of(asker, provider, key).await else {
        return Asked::Failed;
    };
    let believed = {
        let known = ids.iter().map(String::as_str).collect();
        asker.services.site.models.catalog.trusts(provider, &known)
    };
    if believed {
        Asked::Listed(ids)
    } else {
        Asked::Failed
    }
}

/// Whether a list of words holds one; nothing when it is no such list.
fn holds(list: &Value, word: &str) -> Option<bool> {
    if list.is_nullish() {
        return Some(false);
    }
    let words = list.as_array().filter(|words| words.len() <= WORDS)?;
    let words: Vec<&str> = words.iter().map(Value::as_str).collect::<Option<_>>()?;
    Some(words.contains(&word))
}

fn efforts(list: &Value) -> Option<Vec<String>> {
    if list.is_nullish() {
        return Some(Vec::new());
    }
    let efforts = list.as_array().filter(|list| list.len() <= EFFORTS)?;
    let plain = |letter: u8| letter.is_ascii_alphanumeric() || matches!(letter, b'.' | b'_' | b'-');
    let word = |effort: &Value| {
        let word = effort.at("effort").as_str()?;
        let whole = (1..=64).contains(&word.len()) && word.bytes().all(plain);
        whole.then(|| word.to_owned())
    };
    efforts.iter().map(word).collect()
}

/// The models an account can call. One that cannot be read spoils the list, so that a broken
/// answer never hides models.
fn of_account(body: &Value) -> Option<Vec<OfAccount>> {
    let models = body.at("models").as_array();
    let models = models.filter(|models| models.len() <= ACCOUNT_MODELS)?;
    let mut listed = Vec::new();
    for model in models {
        let shown = model.at("visibility").as_str()?;
        let Value::Bool(callable) = model.at("supported_in_api") else {
            return None;
        };
        if shown != "list" || !callable {
            continue;
        }
        let id = model.at("slug").as_str()?;
        let is_name =
            (1..=1024).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_graphic());
        let window = match model.at("context_window") {
            none if none.is_nullish() => None,
            window => {
                let window = window.as_number()?;
                let whole = window.fract() == 0.0 && (1.0..=4_294_967_295.0).contains(&window);
                Some(whole.then_some(window)?)
            }
        };
        let kinds = model.at("input_modalities");
        let images = holds(kinds, "image")?;
        holds(model.at("additional_speed_tiers"), "fast")?;
        listed.push(OfAccount {
            id: is_name.then(|| id.to_owned())?,
            efforts: efforts(model.at("supported_reasoning_levels"))?,
            window,
            images: (!kinds.is_nullish()).then_some(images),
        });
    }
    Some(listed)
}

/// Asks what a ChatGPT account can call.
pub async fn by_account(asker: &Asker, account: &str, token: &str) -> Asked<OfAccount> {
    let asked = async {
        let mut headers = HeaderMap::new();
        for (name, value) in [
            ("authorization", format!("Bearer {token}")),
            ("chatgpt-account-id", account.to_owned()),
            ("originator", "rakazo".into()),
            ("accept", "application/json".into()),
        ] {
            let (name, value) = header(name, &value).ok()?;
            headers.insert(name, value);
        }
        let request = request(ACCOUNT_URL, headers, empty()).ok()?;
        let client = &asker.services.outside.plain;
        let answer = ask(asker, client, request, ACCOUNT_LIMIT, ACCOUNT_BYTES).await;
        let answer = answer.ok().filter(|answer| answer.status.is_success())?;
        of_account(&json(&answer.body.ok()?)?)
    };
    asked.await.map_or(Asked::Failed, Asked::Listed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(model: &str) -> Option<Vec<OfAccount>> {
        of_account(&parse_json(&format!(r#"{{"models":[{model}]}}"#)).unwrap())
    }

    #[test]
    fn an_account_lists_what_it_can_call() {
        let model = |rest: &str| {
            read(&format!(
                r#"{{"visibility":"list","supported_in_api":true,"slug":"a"{rest}}}"#
            ))
        };
        let plain = OfAccount {
            id: "a".into(),
            efforts: Vec::new(),
            window: None,
            images: None,
        };
        assert_eq!(model(""), Some(vec![plain]));
        let whole = r#","context_window":9,"input_modalities":["text"],"supported_reasoning_levels":[{"effort":"ultra"},{"effort":"low"}]"#;
        let whole = model(whole).unwrap().remove(0);
        assert_eq!((whole.window, whole.images), (Some(9.0), Some(false)));
        assert_eq!(whole.levels(), ["low"]);
        for broken in [
            r#","context_window":0.5"#,
            r#","input_modalities":"image""#,
            r#","supported_reasoning_levels":[{}]"#,
        ] {
            assert_eq!(model(broken), None, "{broken}");
        }
        assert_eq!(read(r#"{"visibility":"list"}"#), None);
        let hidden = r#"{"visibility":"hide","supported_in_api":true}"#;
        assert_eq!(read(hidden), Some(Vec::new()));
    }
}
