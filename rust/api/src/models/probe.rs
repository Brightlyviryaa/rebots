//! Which models a server lists, for a member's key or without one. Mirrors the listing half of
//! `packages/adapters/src/runtime/pi/models/pi-openai-compatible-provider.ts`, and the probes of
//! `apps/api/src/routes/models.ts`.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::Duration;

use http::StatusCode;
use http::header::{ACCEPT, HeaderMap, HeaderValue};
use rakazo_contract::value::{Object, Value};
use rakazo_core::body::empty;
use rakazo_core::connection_errors::{Given, sanitize};
use rakazo_core::failure::Failure;
use rakazo_core::fetch;
use rakazo_core::js::{length, trim};
use rakazo_db::query::Queries;
use rakazo_db::value::Param;
use regress::Regex;
use tokio::time::Instant;
use url::Url;

use super::catalog::COMPATIBLE;
use super::outside::{Asker, ask, header, json, models_of, request};
use super::roles::{bad, check_provider};
use super::secret::{SERVER, field, kind, open, parse};
use super::server::{base_url, preset};
use super::{Connections, every, newest, require_own};
use crate::rpc::Call;
use crate::rpc::error::Error;

const BY_HAND: &str = "You can still Connect with an explicit model id.";
const TOO_MANY: &str = "Model server returned too many or overly long model ids";
pub const KEY_REFUSED: &str = "API key was rejected by the provider.";
const UNSURE: &str = "Could not verify the API key. Try again.";
const UNREACHABLE: &str = "Could not reach the model server. Check that it's running.";

/// How long a provider may take to say whether a key is one.
pub const KEY_CHECK: Duration = Duration::from_secs(30);
const LISTING: Duration = Duration::from_secs(5);
const ID_LENGTH: usize = 256;
/// Hosts that list their models without a key, and where they refuse a wrong one.
const KEYED: [(&str, &str); 2] = [
    ("ollama.com", "https://ollama.com/api/balance"),
    ("api.deepinfra.com", "https://api.deepinfra.com/v1/me"),
];
/// Lists every model it hosts, and says which ones chat.
const TAGGED: &str = "api.deepinfra.com";

/// A server to ask.
pub struct Wanted<'a> {
    pub url: &'a str,
    pub key: &'a str,
    /// What the member has it sent besides.
    pub headers: Option<&'a Object>,
    /// Whether it speaks as Anthropic's does.
    pub anthropic: bool,
    /// Whether it is a known service, which may list more.
    pub is_known: bool,
    /// Whether the catalog gives its address, so that no operator keeps members from it.
    pub is_given: bool,
}

#[derive(Default)]
pub struct Listed {
    pub ids: Vec<String>,
    /// The server's names for some of them.
    pub labels: Object,
}

fn by_hand(message: &str) -> String {
    format!("{message} {BY_HAND}")
}

/// What to tell a member whose server could not be asked, or stopped in the middle of its answer.
fn unanswered(failure: &Failure, cut: bool) -> String {
    if failure.is(fetch::LATE) {
        return by_hand("Model server probe timed out.");
    }
    if failure.is(fetch::TOO_LONG) {
        return by_hand("Model server response is too large.");
    }
    let mut cause = Some(failure);
    while let Some(failure) = cause {
        if failure.code.as_deref() == Some("ECONNREFUSED") {
            return UNREACHABLE.into();
        }
        cause = failure.cause.as_deref();
    }
    if cut {
        "terminated (other side closed)"
    } else {
        "fetch failed"
    }
    .into()
}

/// A value for a header, or what the member is told is wrong with it.
fn put(headers: &mut HeaderMap, name: &str, value: &str) -> Result<(), String> {
    let wide = value
        .encode_utf16()
        .enumerate()
        .find(|(_, unit)| *unit > 255);
    if let Some((index, unit)) = wide {
        return Err(format!(
            "Cannot convert argument to a ByteString because the character at index {index} has a value of {unit} which is greater than 255."
        ));
    }
    if value.contains(['\0', '\r', '\n']) {
        return Err(format!(
            "Headers.append: \"{value}\" is an invalid header value."
        ));
    }
    let (name, value) = header(name, value).map_err(|_| "fetch failed")?;
    headers.insert(name, value);
    Ok(())
}

/// Some servers list their models to anyone. Those are asked elsewhere whether the key is one.
async fn check_key(asker: &Asker, host: &str, key: &str) -> Result<(), String> {
    let Some((_, url)) = KEYED.iter().find(|(own, _)| *own == host) else {
        return Ok(());
    };
    if key.is_empty() {
        return Err(KEY_REFUSED.into());
    }
    let services = &asker.services;
    let url = Url::parse(url).map_err(|_| UNSURE)?;
    let rules = &services.site.models.servers;
    rules.check(&url, false).map_err(|_| UNSURE)?;
    let mut headers = HeaderMap::new();
    put(&mut headers, "authorization", &format!("Bearer {key}")).map_err(|_| UNSURE)?;
    let request = request(url.as_str(), headers, empty()).map_err(|_| UNSURE)?;
    let answer = ask(asker, &services.outside.servers, request, KEY_CHECK, 4_096).await;
    match answer.map_err(|_| UNSURE)?.status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(KEY_REFUSED.into()),
        status if status.is_success() => Ok(()),
        _ => Err(UNSURE.into()),
    }
}

/// The server's name for a model, unless it gives away what the server was asked with.
fn label(model: &Value, given: &Given) -> Option<String> {
    static NAME: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::with_flags(r"^[^\p{Cc}\p{Cf}\p{Cs}]+$", "u").ok());
    let names = [model.at("display_name"), model.at("name")];
    let mut names = names.into_iter().filter_map(Value::as_str).map(trim);
    let name = names.find(|name| {
        length(name) <= ID_LENGTH
            && NAME
                .as_ref()
                .is_some_and(|pattern| pattern.find(name).is_some())
            && !given.is_in(name)
    });
    name.map(str::to_owned)
}

/// Whether the server says that a model does something else than chat.
fn does_not_chat(model: &Value) -> bool {
    let tags = model.at("metadata").at("tags").as_array();
    let tags = tags.filter(|tags| !tags.is_empty());
    tags.is_some_and(|tags| !tags.iter().any(|tag| tag.as_str() == Some("chat")))
}

impl Listed {
    /// Adds a page, and answers how many models it has.
    fn add(
        &mut self,
        page: &Value,
        tagged: bool,
        most: usize,
        given: &Given,
    ) -> Result<usize, String> {
        let lists = [page.at("data"), page.at("models")];
        let Some(models) = lists.into_iter().find_map(Value::as_array) else {
            let lacks = "Model server response did not include a models list.";
            return Err(by_hand(lacks));
        };
        let before = self.ids.len();
        for model in models {
            let id = trim(model.at("id").as_str().unwrap_or_default());
            if id.is_empty() || (tagged && does_not_chat(model)) {
                continue;
            }
            if length(id) > ID_LENGTH || self.ids.len() >= most {
                return Err(TOO_MANY.into());
            }
            self.ids.push(id.to_owned());
            if let Some(label) = label(model, given) {
                self.labels.insert(id, label);
            }
        }
        Ok(self.ids.len() - before)
    }
}

/// Asks a server which models it has, or answers what to tell the member.
pub async fn list(asker: &Asker, wanted: &Wanted<'_>) -> Result<Listed, String> {
    let services = &asker.services;
    let rules = &services.site.models.servers;
    let url = Url::parse(&base_url(wanted.url)?).map_err(|_| "Invalid URL")?;
    rules.check(&url, wanted.is_given)?;
    let key = trim(wanted.key);
    let own = wanted.headers.filter(|headers| !headers.is_empty());
    rules.check_secret(&url, !key.is_empty(), own.is_some())?;
    let host = url.host_str().unwrap_or_default();
    check_key(asker, host, key).await?;

    let end = Instant::now() + LISTING;
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    let bearer = if key.is_empty() || wanted.anthropic {
        String::new()
    } else {
        format!("Bearer {key}")
    };
    if wanted.anthropic {
        headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
        if !key.is_empty() {
            put(&mut headers, "x-api-key", key)?;
        }
    } else if !bearer.is_empty() {
        put(&mut headers, "authorization", &bearer)?;
    }
    let mut secrets = vec![wanted.key, bearer.as_str()];
    for (name, value) in own.into_iter().flat_map(Object::iter) {
        let value = value.as_str().unwrap_or_default();
        put(&mut headers, trim(name), trim(value))?;
        secrets.push(value);
    }
    let given = Given::new(&secrets);

    let (most, bytes) = if wanted.is_known {
        (8_000, 8 * 1024 * 1024)
    } else {
        (4_000, 2 * 1024 * 1024)
    };
    // A server on the member's own computer has another name for one in a container.
    let mut page = rules.reached(&url);
    let is_near = rules.is_private(page.host_str().unwrap_or_default());
    rules.check(&page, wanted.is_given)?;
    let path = format!("{}/models", page.path().trim_end_matches('/'));
    page.set_path(&path);
    let client = if is_near {
        &services.outside.near
    } else {
        &services.outside.servers
    };
    let mut listed = Listed::default();
    let mut cursors: Vec<String> = Vec::new();
    loop {
        let request = request(page.as_str(), headers.clone(), empty());
        let request = request.map_err(|_| "fetch failed")?;
        let left = end.saturating_duration_since(Instant::now());
        let answer = ask(asker, client, request, left, bytes).await;
        let answer = answer.map_err(|failure| unanswered(&failure, false))?;
        let status = answer.status;
        if status.is_redirection() {
            return Err(by_hand("Model server redirects are not allowed."));
        }
        if !status.is_success() {
            let status = status.as_u16();
            return Err(by_hand(&format!("Model server returned {status}.")));
        }
        if matches!(status, StatusCode::NO_CONTENT | StatusCode::RESET_CONTENT) {
            return Err(by_hand("Model server returned an empty response."));
        }
        let body = answer.body.map_err(|failure| unanswered(&failure, true))?;
        let body = json(&body).ok_or_else(|| by_hand("Model server returned invalid JSON."))?;
        let tagged = host == TAGGED;
        let added = listed.add(&body, tagged, most, &given)?;
        if !wanted.anthropic || !matches!(body.at("has_more"), Value::Bool(true)) {
            return Ok(listed);
        }
        let cursor = body.at("last_id").as_str().unwrap_or_default();
        let seen = cursors.iter().any(|known| known == cursor);
        if trim(cursor).is_empty() || length(cursor) > ID_LENGTH || seen || added == 0 {
            return Err(by_hand("Model server returned invalid pagination."));
        }
        if listed.ids.len() >= most {
            return Err(TOO_MANY.into());
        }
        cursors.push(cursor.to_owned());
        let mut query = page.query_pairs_mut();
        query.clear().append_pair("after_id", cursor);
    }
}

/// What went wrong as its member may see it, without what the server was asked with.
fn refusal(message: &str, key: &str, headers: Option<&Object>) -> Error {
    let values = headers.into_iter().flat_map(Object::values);
    let mut secrets: Vec<&str> = values.filter_map(Value::as_str).collect();
    // A short value is only hidden as a whole word, but a server can repeat it anywhere.
    if secrets.iter().any(|value| length(trim(value)) < 8) {
        return bad("Could not list models");
    }
    secrets.push(key);
    bad(sanitize(message, &secrets))
}

/// The key and headers a member saved for the address. Those of one connection belong together.
async fn borrowed(
    call: &Call,
    url: &str,
    connection: Option<&str>,
) -> Result<Option<(String, Option<Object>)>, Error> {
    let Ok(url) = base_url(url) else {
        return Ok(None);
    };
    let connections = Connections::new(call, &call.db);
    let mut all = every(&call.db, &call.actor, COMPATIBLE).await?;
    match connection {
        Some(id) => all.retain(|one| one.connection.id == id),
        None => {
            let best = connections.choose(COMPATIBLE, None).await?;
            let is_best = |id: &str| best.as_ref().is_some_and(|best| best.id == id);
            all.sort_by_key(|one| (!is_best(&one.connection.id), newest(one)));
        }
    }
    let ids: Vec<&str> = all
        .iter()
        .map(|one| one.connection.secret_id.as_str())
        .collect();
    let sql = r#"SELECT "id", "ciphertext" FROM "secrets"
        WHERE "id" = ANY($1) AND "userId" = $2 AND "spaceId" IS NULL"#;
    let owned: Vec<String> = ids.iter().map(|id| (*id).to_owned()).collect();
    let params: [&dyn Param; 2] = [&owned, &call.actor.user_id];
    let rows = call.db.rows(sql, &params).await?;
    let mut sealed: HashMap<&str, &str> = HashMap::new();
    for row in &rows {
        sealed.insert(row.try_get(0)?, row.try_get(1)?);
    }
    for id in ids {
        let Some(sealed) = sealed.get(id) else {
            continue;
        };
        let opened = open(&call.services, sealed, id, "probe").await.ok();
        let saved = opened.and_then(|plain| parse(&call.services.contract, &plain).ok());
        let own =
            |saved: &_| kind(saved) == SERVER && field(saved, "baseUrl").as_str() == Some(&url);
        let Some(saved) = saved.filter(own) else {
            continue;
        };
        let key = field(&saved, "apiKey").as_str();
        let key = key.filter(|key| !trim(key).is_empty());
        let headers = field(&saved, "headers").as_object();
        if key.is_some() || headers.is_some() {
            return Ok(Some((key.unwrap_or_default().into(), headers.cloned())));
        }
    }
    Ok(None)
}

/// The models of a member's own server, as `models/probeOpenAiCompatible` answers them.
pub async fn of_server(call: &Call, input: &Value) -> Result<Value, Error> {
    require_own(call).await?;
    check_provider(call, COMPATIBLE)?;
    let text = |name: &str| input.at(name).as_str().unwrap_or_default();
    let url = text("baseUrl");
    let known = preset(url);
    let mut key = text("apiKey").to_owned();
    let mut headers = input.at("headers").as_object().cloned();
    let lacks = trim(&key).is_empty() || headers.is_none();
    if lacks && !known.is_some_and(|known| known.is_public) {
        let connection = Some(text("credentialId")).filter(|id| !id.is_empty());
        // What is saved but cannot be read keeps nobody from asking without it.
        if let Ok(Some((saved, own))) = borrowed(call, url, connection).await {
            if trim(&key).is_empty() {
                key = saved;
            }
            headers = headers.or(own);
        }
    }
    let wanted = Wanted {
        url,
        key: &key,
        headers: headers.as_ref(),
        anthropic: text("apiProtocol") == "anthropic-messages",
        is_known: known.is_some(),
        is_given: false,
    };
    match list(&Asker::of(call), &wanted).await {
        Ok(listed) => {
            let mut answer = Object::from_iter([("models", texts(listed.ids))]);
            if !listed.labels.is_empty() {
                answer.insert("modelLabels", listed.labels);
            }
            Ok(answer.into())
        }
        Err(message) => Err(refusal(&message, &key, headers.as_ref())),
    }
}

/// The models a key has at a provider of the catalog, as `models/probeCatalog` answers them.
pub async fn of_catalog(call: &Call, provider: &str, key: &str) -> Result<Value, Error> {
    require_own(call).await?;
    check_provider(call, provider)?;
    match models_of(&Asker::of(call), provider, key).await {
        Ok(ids) => Ok(Object::from_iter([("models", texts(ids))]).into()),
        Err(message) => Err(refusal(&message, key, None)),
    }
}

fn texts(ids: Vec<String>) -> Value {
    Value::Array(ids.into_iter().map(Value::from).collect())
}
