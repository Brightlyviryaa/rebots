//! Adds a source of tools or a skill that a member entered, once it answered. Mirrors
//! `capabilities.install` and `persistCapabilityInstall` in `apps/api/src/routes/capabilities.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::connection_errors::long_lines;
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, length, trim};
use rakazo_core::sealed::digest;
use rakazo_db::query::{Options, Queries};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};
use rakazo_mcp::apis::source::{Checked, Source};
use serde_json::{Map, json};

use crate::integrations::capabilities::{COLUMNS, shown};
use crate::integrations::permits::{self, Own};
use crate::integrations::plugins;
use crate::integrations::presets::{self, Preset};
use crate::integrations::servers::address::{network, told};
use crate::models::outside::Asker;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};
use crate::spaces::policy::tool_key;

type Config = Map<String, serde_json::Value>;

/// As long as a configuration can be, as JSON.
const LONGEST: usize = 2_000_000;
/// Shorter credentials turn up in other texts by chance.
const TELLING: usize = 8;

fn refused(message: &str) -> Error {
    Refused::new("BAD_REQUEST", 400, message).into()
}

/// Whether a credential, or a long line of it, is anywhere in a value.
fn holds(value: &serde_json::Value, parts: &[&str]) -> bool {
    let has = |text: &str| parts.iter().any(|part| text.contains(part));
    match value {
        serde_json::Value::String(text) => has(text),
        serde_json::Value::Array(items) => items.iter().any(|item| holds(item, parts)),
        serde_json::Value::Object(fields) => fields
            .iter()
            .any(|(name, value)| has(name) || holds(value, parts)),
        plain => has(&json_text(plain)),
    }
}

/// What a member adds.
struct Added<'a> {
    kind: &'a str,
    name: &'a str,
    /// Where it is, and its settings. A tool server or an API has answered.
    checked: Checked,
    credential: Option<&'a str>,
}

fn source<'a>(call: &Call, address: &'a str, credential: Option<&'a str>) -> Source<'a> {
    Source {
        address,
        credential,
        network: network(&Asker::of(call)),
    }
}

/// A tool server that lists its tools. One of those offered by name is where that is, and is
/// signed in to as that is.
async fn server(
    call: &Call,
    address: &str,
    mut config: Config,
    credential: Option<&str>,
) -> Result<Checked, Failure> {
    let preset = config.get("preset").and_then(serde_json::Value::as_str);
    let preset = preset.and_then(presets::exact);
    let url = preset.and_then(|preset| preset.url.as_deref());
    if let Some(preset) = preset {
        let way = if preset.no_auth { "none" } else { "bearer" };
        config.insert("auth".into(), json!({ "type": way }));
    }
    let name = preset.filter(|_| url.is_some());
    let name = name.map_or("custom", |preset| &preset.id);
    let source = source(call, url.unwrap_or(address), credential);
    let limits = call.services.outside.tools.limits;
    source.server(name, &config, limits).await
}

pub async fn install(call: &Call, input: &Value) -> Result<Value, Error> {
    let kind = given(input, "kind");
    if kind == "plugin" {
        return plugins::install::install(call, input).await;
    }
    if input.at("organization").is_truthy() {
        let message = "Only plugins can be shared here.";
        return Err(ClientError::new(Kind::BadRequest, message).into());
    }
    if let Some(own) = own(kind) {
        permits::assert_personal(&call.db, &call.actor.space_id, own).await?;
        permits::assert_tool(&call.db, &call.actor, &[]).await?;
    }
    let address = trim(given(input, "source"));
    let credential = input.at("credential").as_str().map(trim);
    let credential = credential.filter(|credential| !credential.is_empty());
    let config = serde_json::Value::from(input.at("config").clone());
    if let Some(credential) = credential.filter(|credential| length(credential) >= TELLING) {
        let lines = long_lines(credential);
        let parts: Vec<&str> = std::iter::once(credential).chain(lines).collect();
        if address.contains(credential) || holds(&config, &parts) {
            let message = "Put credentials only in the encrypted credential field";
            return Err(refused(message));
        }
    }
    if length(&json_text(&config)) > LONGEST {
        return Err(refused("Capability configuration is too large"));
    }
    if credential.is_some() && own(kind).is_none() {
        let message = "Credentials are only accepted for MCP, API, and GraphQL tool sources";
        return Err(refused(message));
    }
    let config = match config {
        serde_json::Value::Object(config) => config,
        _ => Config::new(),
    };
    let checked = match kind {
        "mcp" => server(call, address, config, credential).await,
        "api" => source(call, address, credential).rest(&config).await,
        "graphql" => source(call, address, credential).graphql(&config).await,
        _ => Ok(Checked {
            address: address.to_owned(),
            config,
        }),
    };
    let added = Added {
        kind,
        name: given(input, "name"),
        checked: checked.map_err(told)?,
        credential,
    };
    add(call, added).await
}

/// Adds one of the tool servers offered by name, to which the member signed in with this token.
pub async fn install_preset(call: &Call, preset: &Preset, token: &str) -> Result<Value, Error> {
    let config = Config::from_iter([("preset".into(), json!(preset.id))]);
    let address = preset.url.as_deref().unwrap_or_default();
    let added = Added {
        kind: "mcp",
        name: &preset.name,
        checked: server(call, address, config, Some(token))
            .await
            .map_err(told)?,
        credential: Some(token),
    };
    add(call, added).await
}

/// What the organization can keep a member from having of their own, of the kinds of sources.
fn own(kind: &str) -> Option<Own> {
    match kind {
        "mcp" => Some(Own::Server),
        "api" | "graphql" => Some(Own::Api),
        _ => None,
    }
}

async fn add(call: &Call, added: Added<'_>) -> Result<Value, Error> {
    let Added {
        kind,
        name,
        checked: Checked { address, config },
        credential,
    } = added;
    let config = serde_json::Value::Object(config);
    let contents = json!({ "kind": kind, "source": address, "config": config });
    let contents = format!("sha256:{}", digest(json_text(&contents)));
    let sealed = match credential {
        Some(credential) => {
            let id = row_id::create()?;
            let text = call.services.sealer.seal(credential, &id).await?;
            Some((id, text))
        }
        None => None,
    };
    let actor = &call.actor;
    let (id, now) = (row_id::create()?, Timestamp::now());
    let tx = call.db.begin(Options::default()).await?;
    if let Some((id, text)) = &sealed {
        // What a member adds reaches all of their Spaces, so that its secret is of none.
        let sql = r#"INSERT INTO "secrets" ("id", "userId", "kind", "ciphertext", "createdAt")
            VALUES ($1, $2, 'connector', $3, $4)"#;
        tx.execute(sql, &[id, &actor.user_id, text, &now]).await?;
    }
    if let Some(own) = own(kind) {
        permits::assert_personal(&tx, &actor.space_id, own).await?;
    }
    let sql = r#"INSERT INTO "capability_installs" ("id", "spaceId", "userId", "allSpaces", "kind", "name", "source",
            "version", "digest", "secretId", "config", "createdAt")
        VALUES ($1, $2, $3, true, $4, $5, $6, '1.0.0', $7, $8, $9, $10)"#;
    let params: [&dyn Param; 10] = [
        &id,
        &actor.space_id,
        &actor.user_id,
        &kind,
        &Name(trim(name)),
        &address,
        &contents,
        &sealed.as_ref().map(|(id, _)| id),
        &config,
        &now,
    ];
    tx.execute(sql, &params).await?;
    if own(kind).is_some() {
        let keys = [tool_key("capability", &id)];
        permits::allow(&tx, actor, &call.caller, &keys).await?;
    }
    let sql =
        format!(r#"SELECT {COLUMNS} FROM "capability_installs" AS item WHERE item."id" = $1"#);
    let row = tx.first(&sql, &[&id]).await?.ok_or(Error::Missing)?;
    tx.commit().await?;
    call.services
        .signals
        .space_changed(&actor.space_id, "capabilities");
    shown(call, &row, None)
}
