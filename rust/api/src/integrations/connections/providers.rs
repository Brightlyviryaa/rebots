//! The providers of app connections that are set up here: with credentials an administrator saved,
//! or else the environment's. Mirrors
//! `packages/adapters/src/integrations/integration-provider-settings.ts`.

use std::sync::{Arc, Mutex};

use rakazo_connectors::Provider;
use rakazo_connectors::composio::Composio;
use rakazo_connectors::digitalocean::DigitalOcean;
use rakazo_connectors::hidden::shown;
use rakazo_connectors::pipedream::{self, Pipedream};
use rakazo_core::failure::Failure;
use rakazo_core::js::{length, parse_json, trim};
use rakazo_core::locks::hold;
use rakazo_core::logging::{Level, Logger};
use rakazo_core::sealed::digest;
use rakazo_core::secrets::Secret;
use rakazo_core::upstream::HttpClient;
use rakazo_db::query::Queries;
use serde_json::Value;

use crate::rpc::Services;
use crate::rpc::error::Error;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Id {
    Composio,
    Pipedream,
    DigitalOcean,
}

impl Id {
    /// In the order in which their apps are listed.
    pub const ALL: [Self; 3] = [Self::Composio, Self::Pipedream, Self::DigitalOcean];
    /// Whose app is meant where that is not said.
    pub const USUAL: Self = Self::Composio;

    pub fn name(self) -> &'static str {
        match self {
            Self::Composio => "composio",
            Self::Pipedream => "pipedream",
            Self::DigitalOcean => "digitalocean",
        }
    }

    pub fn of(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.name() == name)
    }
}

/// Credentials of one.
enum Config {
    Composio(String),
    Pipedream {
        client: String,
        secret: String,
        project: String,
        is_production: bool,
    },
    DigitalOcean(String),
}

const LONG: usize = 16_384;
const SHORT: usize = 512;

impl Config {
    fn read(id: Id, stored: &str) -> Result<Self, Failure> {
        let stored: Value = parse_json(stored)?;
        let refused = |name: &str| {
            let message = format!("Integration provider configuration has no usable {name}");
            Failure::new(message)
        };
        let text = |name: &str, most: usize| {
            let text = stored.get(name).and_then(Value::as_str).map(trim);
            let text = text.filter(|text| !text.is_empty() && length(text) <= most);
            text.map(str::to_owned).ok_or_else(|| refused(name))
        };
        let of = stored.get("provider").and_then(Value::as_str);
        let of = of.and_then(Id::of).ok_or_else(|| refused("provider"))?;
        let config = match of {
            Id::Composio => Self::Composio(text("apiKey", LONG)?),
            Id::Pipedream => Self::Pipedream {
                client: text("clientId", SHORT)?,
                secret: text("clientSecret", LONG)?,
                project: text("projectId", SHORT)?,
                is_production: match stored.get("environment").map(Value::as_str) {
                    None | Some(Some("production")) => true,
                    Some(Some("development")) => false,
                    _ => return Err(refused("environment")),
                },
            },
            Id::DigitalOcean => Self::DigitalOcean(text("token", LONG)?),
        };
        if of != id {
            let message = "Integration provider configuration does not match";
            return Err(Failure::new(message));
        }
        Ok(config)
    }

    fn usual(id: Id, env: Env) -> Option<Self> {
        let given = |name: &str| {
            let given = env(name).map(|given| trim(&given).to_owned());
            given.filter(|given| !given.is_empty())
        };
        match id {
            Id::Composio => {
                let key = env("COMPOSIO_API_KEY").filter(|key| !key.is_empty());
                key.map(Self::Composio)
            }
            Id::Pipedream => Some(Self::Pipedream {
                client: given("PIPEDREAM_CLIENT_ID")?,
                secret: given("PIPEDREAM_CLIENT_SECRET")?,
                project: given("PIPEDREAM_PROJECT_ID")?,
                is_production: env("PIPEDREAM_ENVIRONMENT").as_deref() == Some("production"),
            }),
            Id::DigitalOcean => given("DIGITALOCEAN_ACTION_GATEWAY_TOKEN")
                .or_else(|| given("DIGITALOCEAN_TOKEN"))
                .map(Self::DigitalOcean),
        }
    }
}

/// One with credentials that were saved, by what they were saved as.
#[derive(Clone)]
struct Saved {
    sealed: String,
    digest: String,
    provider: Provider,
}

pub struct Providers {
    http: HttpClient,
    log: Logger,
    /// By which providers know members without learning who they are.
    identity: Secret,
    /// Where Composio is, unless where it says.
    composio: Option<String>,
    usual: [Option<Provider>; 3],
    saved: Mutex<[Option<Saved>; 3]>,
}

/// A provider as it was found, which others may have replaced since.
pub struct Prepared {
    pub id: Id,
    pub provider: Option<Provider>,
    sealed: Option<String>,
}

async fn sealed(db: &impl Queries, id: Id) -> Result<Option<String>, Error> {
    let sql = r#"SELECT "ciphertext" FROM "integration_provider_configs" WHERE "id" = $1"#;
    let row = db.first(sql, &[&id.name()]).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

impl Prepared {
    /// Whether the credentials are still the ones in use.
    pub async fn is_current(&self, db: &impl Queries) -> Result<bool, Error> {
        Ok(sealed(db, self.id).await? == self.sealed)
    }
}

impl Providers {
    pub fn from_env(
        env: Env,
        http: HttpClient,
        log: Logger,
        identity: Secret,
    ) -> Result<Self, String> {
        let mut providers = Self {
            http,
            log,
            identity,
            composio: env("COMPOSIO_BASE_URL").filter(|address| !address.is_empty()),
            usual: Default::default(),
            saved: Mutex::default(),
        };
        let mut usual: [Option<Provider>; 3] = Default::default();
        for (id, place) in Id::ALL.into_iter().zip(&mut usual) {
            if let Some(config) = Config::usual(id, env) {
                let made = providers.make(config);
                let unusable = |_| format!("The {} credentials cannot be sent", id.name());
                *place = Some(made.map_err(unusable)?);
            }
        }
        providers.usual = usual;
        Ok(providers)
    }

    fn make(&self, config: Config) -> Result<Provider, Failure> {
        let http = self.http.clone();
        let identity = self.identity.reveal().to_owned();
        Ok(match config {
            Config::Composio(key) => {
                let address = self.composio.as_deref();
                let made = Composio::new(http, address, &key, self.log.clone())?;
                Provider::Composio(Arc::new(made))
            }
            Config::Pipedream {
                client,
                secret,
                project,
                is_production,
            } => {
                let settings = pipedream::Settings {
                    client,
                    secret,
                    project,
                    is_production,
                    identity,
                };
                let made = Pipedream::new(http, settings, self.log.clone());
                Provider::Pipedream(Arc::new(made))
            }
            Config::DigitalOcean(token) => {
                Provider::DigitalOcean(Arc::new(DigitalOcean::new(http, token, identity)))
            }
        })
    }

    /// Every use reads the credentials anew, so that each process sees them change. The provider
    /// stays the same as long as they do, with what it knows.
    pub async fn prepare(
        &self,
        services: &Services,
        db: &impl Queries,
        id: Id,
    ) -> Result<Prepared, Error> {
        let at = id as usize;
        let Some(sealed) = sealed(db, id).await? else {
            if let Some(saved) = hold(&self.saved).get_mut(at) {
                *saved = None;
            }
            return Ok(Prepared {
                id,
                provider: self.usual.get(at).cloned().flatten(),
                sealed: None,
            });
        };
        let record = format!("integration-provider:{}", id.name());
        let opened = services.sealer.open(&sealed, &record).await?;
        let digest = digest(&opened);
        let known = hold(&self.saved).get(at).cloned().flatten();
        let known = known.filter(|known| known.sealed == sealed && known.digest == digest);
        let provider = match known {
            Some(known) => known.provider,
            None => {
                let provider = self.make(Config::read(id, &opened)?)?;
                if let Some(saved) = hold(&self.saved).get_mut(at) {
                    *saved = Some(Saved {
                        sealed: sealed.clone(),
                        digest,
                        provider: provider.clone(),
                    });
                }
                provider
            }
        };
        Ok(Prepared {
            id,
            provider: Some(provider),
            sealed: Some(sealed),
        })
    }

    /// Reads which apps there are before anyone asks.
    pub async fn warm(&self, services: &Services) {
        let db = services
            .db
            .system("read which providers of apps are set up");
        for id in Id::ALL {
            let warmed = async {
                let prepared = self.prepare(services, &db, id).await;
                match prepared.map_err(Error::into_failure)?.provider {
                    Some(provider) => provider.warm().await,
                    None => Ok(()),
                }
            };
            if let Err(failure) = warmed.await {
                not_listed(&self.log, id, &failure);
            }
        }
    }
}

/// Says why the apps of a provider are missing.
pub fn not_listed(log: &Logger, id: Id, failure: &Failure) {
    let message = format!("{} catalog could not be loaded", id.name());
    log.emit(Level::Warn, &message, Some(&shown(failure)), &[]);
}
