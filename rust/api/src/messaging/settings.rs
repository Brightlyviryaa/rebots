//! Chat apps that administrators connect for the whole server. Their credentials lie sealed beside
//! those of the integration providers. Mirrors
//! `packages/adapters/src/messaging/deployment-messaging-settings.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, parse_json};
use rakazo_db::query::{Isolation, Options, Queries, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};

use super::forms::{self, Config};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// How often turning an app on or off is tried when others change it.
const ATTEMPTS: usize = 3;

/// An app as it was found, which others may have changed since.
#[derive(Clone)]
pub struct Saved {
    pub sealed: String,
    pub config: Config,
}

fn row(provider: &str) -> String {
    format!("messaging-{provider}")
}

fn record(provider: &str) -> String {
    format!("integration-provider:{}", row(provider))
}

fn unknown(provider: &str) -> Error {
    let message = format!("Unknown messaging provider: {provider}");
    ClientError::new(Kind::BadRequest, message).into()
}

/// Opens what was saved. What does not say what the app needs stands for nothing.
async fn open(
    call: &Call,
    provider: &'static str,
    sealed: String,
) -> Result<Option<Saved>, Failure> {
    let services = &call.services;
    let opened = services.sealer.open(&sealed, &record(provider)).await?;
    let read = match parse_json::<serde_json::Value>(&opened) {
        Err(_) => Err("SyntaxError"),
        Ok(stored) => {
            let stored = Value::from(stored);
            let stored = stored.as_object().cloned().unwrap_or_default();
            Config::read(provider, &stored).map_err(|_| "ZodError")
        }
    };
    let config = match read {
        Ok(config) => config,
        Err(reason) => {
            let fields = [("provider", provider.into()), ("reason", reason.into())];
            let message = "deployment messaging configuration unreadable";
            services.log.warn(message, &fields);
            return Ok(None);
        }
    };
    Ok(Some(Saved { sealed, config }))
}

pub async fn load(call: &Call, provider: &str) -> Result<Option<Saved>, Error> {
    let Some(provider) = forms::known(provider) else {
        return Ok(None);
    };
    let sql = r#"SELECT "ciphertext" FROM "integration_provider_configs" WHERE "id" = $1"#;
    let Some(found) = call.db.first(sql, &[&row(provider)]).await? else {
        return Ok(None);
    };
    Ok(open(call, provider, found.try_get(0)?).await?)
}

/// Every app there can be, with what is saved for it. One that cannot be opened stands for none.
pub async fn load_all(call: &Call) -> Result<Vec<(&'static str, Option<Saved>)>, Error> {
    let ids: Vec<String> = forms::all().map(row).collect();
    let sql =
        r#"SELECT "id", "ciphertext" FROM "integration_provider_configs" WHERE "id" = ANY($1)"#;
    let mut found: Vec<(String, String)> = Vec::new();
    for saved in call.db.rows(sql, &[&ids]).await? {
        found.push((saved.try_get(0)?, saved.try_get(1)?));
    }
    let mut apps = Vec::new();
    for provider in forms::all() {
        let id = row(provider);
        let sealed = found.iter().find(|(found, _)| *found == id);
        let mut saved = None;
        if let Some((_, sealed)) = sealed {
            saved = open(call, provider, sealed.clone())
                .await
                .unwrap_or_else(|failure| {
                    let reason = failure.name();
                    let fields = [("provider", provider.into()), ("reason", reason.into())];
                    let message = "deployment messaging configuration load failed";
                    call.services.log.warn(message, &fields);
                    None
                });
        }
        apps.push((provider, saved));
    }
    Ok(apps)
}

fn options() -> Options {
    Options {
        isolation: Isolation::Serializable,
        ..Options::default()
    }
}

/// Whether it was saved: not when others changed what was `expected` to be there.
async fn write(call: &Call, config: &Config, expected: Option<&str>) -> Result<bool, Error> {
    let raw = json_text(&Value::from(config.object()));
    let (id, record) = (row(config.provider), record(config.provider));
    let sealed = call.services.sealer.seal(&raw, &record).await?;
    retry_conflicts(async || {
        let tx = call.db.begin(options()).await?;
        if let Some(expected) = expected {
            let sql = r#"SELECT "ciphertext" FROM "integration_provider_configs" WHERE "id" = $1"#;
            let now = tx.first(sql, &[&id]).await?;
            let now: Option<String> = now.map(|row| row.try_get(0)).transpose()?;
            if now.as_deref() != Some(expected) {
                return Ok(false);
            }
        }
        let sql = r#"INSERT INTO "integration_provider_configs" ("id", "ciphertext", "updatedAt")
            VALUES ($1, $2, $3)
            ON CONFLICT ("id") DO UPDATE SET "ciphertext" = $2, "updatedAt" = $3"#;
        let params: [&dyn Param; 3] = [&id, &sealed, &Timestamp::now()];
        tx.execute(sql, &params).await?;
        tx.commit().await?;
        Ok::<_, Error>(true)
    })
    .await
}

/// Saves what was given over what there is.
pub async fn save(call: &Call, provider: &str, given: &Object) -> Result<Config, Error> {
    let saved = load(call, provider).await?;
    let mut merged = saved.map(|saved| saved.config.object()).unwrap_or_default();
    for (name, value) in given.iter() {
        merged.insert(name, value.clone());
    }
    merged.insert("provider", provider);
    // What was wrong with a credential is not told, so that no message repeats it.
    let config = Config::read(provider, &merged).map_err(|_| {
        let message = format!("Invalid configuration for messaging provider {provider}");
        ClientError::new(Kind::BadRequest, message)
    })?;
    write(call, &config, None).await?;
    Ok(config)
}

pub async fn set_enabled(call: &Call, provider: &str, enabled: bool) -> Result<Config, Error> {
    for _ in 0..ATTEMPTS {
        let Some(saved) = load(call, provider).await? else {
            let message = format!("Messaging provider {provider} is not configured");
            return Err(ClientError::new(Kind::NotFound, message).into());
        };
        let mut config = saved.config;
        if config.enabled == enabled {
            return Ok(config);
        }
        config.enabled = enabled;
        if write(call, &config, Some(&saved.sealed)).await? {
            return Ok(config);
        }
    }
    let message = format!("Messaging provider {provider} changed concurrently; retry the command");
    Err(ClientError::new(Kind::Conflict, message).into())
}

pub async fn remove(call: &Call, provider: &str) -> Result<(), Error> {
    let provider = forms::known(provider).ok_or_else(|| unknown(provider))?;
    let id = row(provider);
    retry_conflicts(async || {
        let tx = call.db.begin(options()).await?;
        let sql = r#"DELETE FROM "integration_provider_configs" WHERE "id" = $1"#;
        tx.execute(sql, &[&id]).await?;
        tx.commit().await?;
        Ok::<_, Error>(())
    })
    .await
}
