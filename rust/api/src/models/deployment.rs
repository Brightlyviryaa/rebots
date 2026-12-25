//! The model this server offers whoever connected none, and what checks actions here. Mirrors
//! `packages/adapters/src/models/deployment-model.ts`, `pi-local-provider-id.ts` and
//! `approvals/auto-review.ts`.

use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_db::query::Queries;

use super::Choice;
use super::catalog::{
    self, COMPATIBLE, LOCAL, OPENROUTER, Shareable, canonical, decision_model, provider, usable,
};
use super::entry::{Catalog, Local, Offering, label, local_models};
use super::secret::{KEY, SERVER, field, kind, open, parse};
use super::server::Servers;
use crate::rpc::Services;
use crate::rpc::error::Error;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

#[derive(Clone)]
pub struct Models {
    pub provider: String,
    pub model: String,
    /// Whether this server can run that model.
    pub configured: bool,
    /// Whether it signs in as the server itself instead of with a key.
    pub host_credentials: bool,
    /// The providers people may connect here; nothing stands for all.
    allowed: Option<HashSet<String>>,
    /// The model an operator named that the catalog does not list.
    named: Option<String>,
    /// What checks actions for people who chose no model for it.
    pub checker: Option<Checker>,
    /// What an operator says of the servers members connect.
    pub servers: Servers,
    /// The models this server offers.
    pub catalog: Arc<Catalog>,
    /// Whether the catalog knows the model that stands in for a script.
    pub knows_scripted: bool,
    /// Whether Docker says that this server runs in one of its containers.
    pub in_docker: bool,
}

#[derive(Clone)]
pub struct Checker {
    pub provider: String,
    pub model: String,
    /// Whether this server can run it on its own.
    pub configured: bool,
}

const SCRIPTED: &str = "scripted";
const JEV: &str = "jev";
/// What the shared model's credential is sealed as.
const RECORD: &str = "deployment-model";

pub fn given(env: Env, name: &str) -> Option<String> {
    let value = trim(&env(name)?).to_owned();
    (!value.is_empty()).then_some(value)
}

/// Whether Google's libraries would find credentials on this server.
fn signed_in_at_google(env: Env) -> bool {
    let set = |name: &str| env(name).filter(|value| !value.is_empty());
    let found = match set("GOOGLE_APPLICATION_CREDENTIALS") {
        Some(path) => Path::new(&path).exists(),
        None => set("HOME").is_some_and(|home| {
            let kept = ".config/gcloud/application_default_credentials.json";
            Path::new(&home).join(kept).exists()
        }),
    };
    let project = set("GOOGLE_CLOUD_PROJECT").or_else(|| set("GCLOUD_PROJECT"));
    let keyed = set("GOOGLE_CLOUD_API_KEY").is_some();
    found && !keyed && project.is_some() && set("GOOGLE_CLOUD_LOCATION").is_some()
}

impl Models {
    pub fn from_env(env: Env) -> Result<Self, String> {
        let local = local_models(env)?;
        let named = given(env, "PI_DEFAULT_MODEL");
        let provider = given(env, "PI_DEFAULT_PROVIDER").unwrap_or_else(|| OPENROUTER.into());
        let known = catalog::provider(&provider);
        let shared = known.and_then(|known| known.deployment.as_ref());
        // An unknown provider gets no key rather than another one's.
        let keyed = shared.is_some_and(|on| env(&on.key_env).is_some_and(|key| !key.is_empty()));
        let as_host = given(env, "PI_DEFAULT_CREDENTIALS").as_deref() == Some("host");
        let host_credentials = named.as_ref().is_some_and(|model| {
            let credentials = known.and_then(|known| known.host_credentials.as_ref());
            let signed_in = match provider.as_str() {
                LOCAL => local.iter().any(|local| local.id == *model),
                "google-vertex" => signed_in_at_google(env),
                _ => credentials.is_some_and(|credentials| credentials.resolved_at_request),
            };
            !keyed && as_host && signed_in
        });
        let usual = || {
            let shared = shared.or_else(|| catalog::provider(OPENROUTER)?.deployment.as_ref());
            shared
                .map(|on| on.default_model.clone())
                .unwrap_or_default()
        };
        let scripted = named.clone().or_else(|| {
            let router = catalog::provider(OPENROUTER)?.deployment.as_ref()?;
            Some(router.default_model.clone())
        });
        let scripted = scripted.unwrap_or_default();
        let allowed = catalog::allowed(&env("RAKAZO_MODEL_PROVIDER_ALLOWLIST").unwrap_or_default());
        let unlisted =
            |model: &String| provider == OPENROUTER && !catalog::lists(OPENROUTER, model);
        let unlisted = named.clone().filter(unlisted);
        let servers = Servers::from_env(env, allowed.as_ref())?;
        let knows_scripted = catalog::lists(OPENROUTER, &scripted);
        let offering = Offering {
            allowed: allowed.as_ref(),
            local: &local,
            servers: &servers,
            named: unlisted.as_deref(),
            scripted,
        };
        let mut models = Self {
            catalog: Arc::new(Catalog::from_env(env, &offering)?),
            servers,
            knows_scripted,
            in_docker: env("RAKAZO_LOOPBACK_HOST").as_deref() == Some("host.docker.internal"),
            model: named.clone().unwrap_or_else(usual),
            configured: keyed || host_credentials,
            host_credentials,
            allowed,
            named: unlisted,
            provider,
            checker: None,
        };
        models.checker = models.checker(env, &local);
        Ok(models)
    }

    /// Settings of its own come first, then a model on the operator's machine, then the default.
    fn checker(&self, env: Env, local: &[Local]) -> Option<Checker> {
        let provider = given(env, "RAKAZO_AUTO_REVIEW_PROVIDER");
        let model = given(env, "RAKAZO_AUTO_REVIEW_MODEL");
        let kind = provider.as_ref().map(|name| name.to_lowercase());
        let kind = kind.unwrap_or_default();
        let of = |provider: &str, model: &str, configured| {
            Some(Checker {
                provider: provider.into(),
                model: model.into(),
                configured,
            })
        };
        if kind == JEV && given(env, "TYPESAFE_API_KEY").is_some() {
            return of(JEV, model.as_deref().unwrap_or("jev-latest"), true);
        }
        if kind == SCRIPTED && env("AGENT_RUNTIME").as_deref() == Some(SCRIPTED) {
            return of(SCRIPTED, SCRIPTED, true);
        }
        let chosen = provider
            .zip(model)
            .filter(|_| kind != JEV && kind != SCRIPTED);
        let (provider, model) = match (chosen, local.first()) {
            (Some(chosen), _) => chosen,
            (None, Some(first)) => (LOCAL.into(), first.id.clone()),
            (None, None) => (self.provider.clone(), self.model.clone()),
        };
        if model.is_empty() {
            return None;
        }
        let configured = match (provider.as_str(), decision_model(&provider, &model)) {
            (JEV, _) => given(env, "TYPESAFE_API_KEY").is_some(),
            (SCRIPTED, _) => true,
            (LOCAL, _) => !local.is_empty(),
            (_, Some(decides)) => {
                let key = decides.key_env.as_deref();
                key.is_some_and(|name| given(env, name).is_some())
            }
            (provider, None) => {
                provider == self.provider && self.configured
                    || provider == OPENROUTER && given(env, "OPENROUTER_API_KEY").is_some()
                    || provider == "anthropic" && given(env, "ANTHROPIC_API_KEY").is_some()
            }
        };
        of(&provider, &model, configured)
    }

    pub fn allows(&self, provider: &str) -> bool {
        let allowed = self.allowed.as_ref();
        allowed.is_none_or(|names| names.contains(canonical(provider)))
    }

    /// Whether an administrator's connection may run this model for everyone.
    fn shareable(&self, provider: &str, model: &str) -> bool {
        // Models only its batch service answers never serve a chat.
        let named = || {
            let named = self.named.as_deref() == Some(model) && !model.ends_with(":batch");
            named && provider == OPENROUTER
        };
        self.allows(provider)
            && (provider == COMPATIBLE || named() || catalog::shareable(provider, model))
    }

    /// The providers an administrator can connect for everyone, in the order of the catalog. A
    /// model the operator named comes before all it lists.
    fn providers(&self) -> Vec<Value> {
        let named = self
            .named
            .as_deref()
            .filter(|id| self.shareable(OPENROUTER, id));
        let mut providers: Vec<_> = catalog::shareable_providers()
            .filter(|of| self.allows(of.id))
            .collect();
        if named.is_some() {
            providers.sort_by_key(|of| of.id != OPENROUTER);
        }
        let model = |id: &str, label: &str| -> Object {
            [("id", id), ("label", label)].into_iter().collect()
        };
        let shown = providers.into_iter().map(|Shareable { id, name, models }| {
            let mut shown: Object = [("id", id), ("name", name)].into_iter().collect();
            if models.is_none() {
                shown.insert("customEndpoint", true);
            }
            let first = named.filter(|_| id == OPENROUTER);
            let first = first.map(|named| model(named, &label(named, named, &[])));
            let listed = models
                .into_iter()
                .flatten()
                .map(|(id, label)| model(id, label));
            shown.insert(
                "models",
                first.into_iter().chain(listed).collect::<Vec<_>>(),
            );
            Value::from(shown)
        });
        shown.collect()
    }
}

/// What administrators saved for the whole server.
#[derive(Default)]
pub struct Settings {
    credits: bool,
    default_provider: Option<String>,
    default_model: Option<String>,
    shared_provider: Option<String>,
    shared_model: Option<String>,
    shared_credential: Option<String>,
    pub computer_host: Option<String>,
    computer_provider: Option<String>,
    computer_credential: Option<String>,
}

impl Settings {
    pub async fn load(db: &impl Queries) -> Result<Self, Error> {
        let sql = r#"SELECT "modelCreditsEnabled", "defaultModelProvider", "defaultModelId",
                "deploymentModelProvider", "deploymentModelId", "deploymentModelCredentialCipher",
                "computerHost", "computerProvider", "computerProviderCipher"
            FROM "deployment_settings" WHERE "id" = 'default'"#;
        let Some(row) = db.first(sql, &[]).await? else {
            return Ok(Self::default());
        };
        Ok(Self {
            credits: row.try_get(0)?,
            default_provider: row.try_get(1)?,
            default_model: row.try_get(2)?,
            shared_provider: row.try_get(3)?,
            shared_model: row.try_get(4)?,
            shared_credential: row.try_get(5)?,
            computer_host: row.try_get(6)?,
            computer_provider: row.try_get(7)?,
            computer_credential: row.try_get(8)?,
        })
    }

    /// The model an administrator connected for everyone, while it applies: one that is paid with
    /// credits always runs on the operator's own connection.
    pub fn shared(&self, models: &Models) -> Option<(&str, &str)> {
        fn whole(value: &Option<String>) -> Option<&str> {
            let value = trim(value.as_deref()?);
            (!value.is_empty()).then_some(value)
        }
        let provider = whole(&self.shared_provider)?;
        let model = whole(&self.shared_model)?;
        let credential = self.shared_credential.as_ref();
        credential.filter(|credential| !credential.is_empty())?;
        (!self.credits && models.shareable(provider, model)).then_some((provider, model))
    }

    /// What administrators see of the shared model. None can be set while members buy theirs.
    pub async fn shown(&self, services: &Services) -> Result<Value, Error> {
        let models = &services.site.models;
        let shared = self.shared(models);
        let credential = self.shared_credential.as_deref().unwrap_or_default();
        let mut shown: Object = [
            ("provider", shared.map(|(provider, _)| provider)),
            ("modelId", shared.map(|(_, model)| model)),
        ]
        .into_iter()
        .collect();
        let mut key_saved = !credential.is_empty();
        if shared.is_some_and(|(provider, _)| provider == COMPATIBLE) {
            let plain = open(services, credential, RECORD, "deployment").await?;
            let stored = parse(&services.contract, &plain)?;
            key_saved = match kind(&stored) {
                SERVER => {
                    shown.insert("baseUrl", field(&stored, "baseUrl").clone());
                    field(&stored, "apiKey").is_truthy()
                }
                KEY => true,
                _ => return Err(Failure::new("Invalid deployment model credential").into()),
            };
        }
        shown.insert("keySaved", key_saved);
        let providers = if self.credits {
            Vec::new()
        } else {
            models.providers()
        };
        shown.insert("providers", providers);
        Ok(shown.into())
    }

    /// Whether another provider than the environment's is the default.
    pub fn names_provider(&self) -> bool {
        let provider = self.default_provider.as_ref();
        provider.is_some_and(|provider| !provider.is_empty())
    }

    /// The main model of people who chose none.
    pub fn main(&self, models: &Models) -> Option<Choice> {
        let shared = self.shared(models);
        let provider = shared
            .map(|(provider, _)| provider)
            .or(self.default_provider.as_deref())
            .unwrap_or(&models.provider);
        let model = shared
            .map(|(_, model)| model)
            .or_else(|| usable(self.default_model.as_deref()))
            .or_else(|| usable(Some(&models.model)))?;
        (!provider.is_empty()).then(|| Choice::of(provider, model))
    }

    /// Where computers run, once an administrator's choice applies.
    pub fn computers<'a>(&'a self, fallback: &'a str) -> &'a str {
        let given = |value: &'a Option<String>| value.as_deref().filter(|value| !value.is_empty());
        let chosen = given(&self.computer_credential).and(given(&self.computer_provider));
        let fixed = matches!(fallback, "desktop" | "fake");
        chosen.filter(|_| !fixed).unwrap_or(fallback)
    }
}

/// The small model of a provider that can check what its main model does.
pub fn review_model(of: &str) -> Option<&'static str> {
    provider(of)?.review_model.as_deref()
}
