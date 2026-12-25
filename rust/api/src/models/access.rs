//! Which connection each model of the catalog would run on for a member. Mirrors
//! `modelCredentialAuthKindsForSpace` in `packages/adapters/src/models/model-selection.ts` and
//! `pi-catalog-availability.ts`.

use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};
use rakazo_contract::value::Value;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::catalog::{CODEX, canonical, usable};
use super::display::{SECRET, Secret};
use super::secret::{SIGNED_IN, Stored, field, kind};
use super::{Connections, chosen};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// What a catalog is for: showing models, or finding out whether one may run. Only the first may
/// go by what settings show of a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Shown,
    Runs,
}

/// The connection that a model runs on.
#[derive(Clone)]
pub struct Slot {
    /// How it signs in; nothing when it cannot be read.
    pub kind: Option<&'static str>,
    pub secret: String,
}

#[derive(Default)]
pub struct Access {
    /// The connection of each provider.
    providers: IndexMap<String, Slot>,
    /// Those of models that were saved on one of their own.
    models: IndexMap<String, IndexMap<String, Slot>>,
    /// The settings of each connection's models, by its secret.
    settings: HashMap<String, Value>,
    /// Every secret above with what was read of it.
    pub secrets: HashMap<String, Secret>,
}

/// A model that a ChatGPT plan does not include though its catalog has it.
const APART: &str = "gpt-5.3-codex-spark";

/// Whether some connections of the provider cannot run the model.
pub fn is_restricted(provider: &str, model: &str) -> bool {
    provider == CODEX && model == APART
}

/// Whether a connection that signs in this way can run a model of the catalog. `auth` is how
/// people may connect the provider, and decides where nobody did.
pub fn runs_with(provider: &str, model: &str, kind: Option<&str>, auth: Option<&str>) -> bool {
    let plan = match kind {
        Some(kind) => kind == SIGNED_IN,
        None => matches!(auth, Some("oauth" | "both")),
    };
    !(plan && is_restricted(provider, model))
}

/// A model of the catalog, or one saved with a connection, and what it would run on.
struct Selected {
    provider: String,
    model: String,
    secret: String,
    own: bool,
}

impl Access {
    pub async fn read(call: &Call, mode: Mode) -> Result<Self, Error> {
        let models = &call.services.site.models;
        let connections = Connections::new(call, &call.db);
        let mut listed = connections.all().await?;
        listed.retain(|listed| models.allows(&listed.connection.provider));
        let mut by_provider: HashMap<String, Vec<_>> = HashMap::new();
        // Those saved with models the catalog does not have come after all it has.
        let mut saved: Vec<(String, String)> = Vec::new();
        for listed in listed {
            let provider = canonical(&listed.connection.provider).to_owned();
            let model = listed.preference.as_ref().and_then(|(id, _)| id.clone());
            let model = model.filter(|model| !model.is_empty());
            saved.extend(model.map(|model| (provider.clone(), model)));
            by_provider.entry(provider).or_default().push(listed);
        }
        let entries = models.catalog.entries().iter();
        let entries = entries.map(|entry| (entry.provider(), entry.id()));
        let saved = saved.iter().map(|(of, id)| (of.as_str(), id.as_str()));
        let selected = entries.chain(saved).filter_map(|(provider, model)| {
            let all = by_provider.get(provider)?;
            let id = usable(Some(model));
            let listed = all.get(chosen(all, id)?)?;
            let saved = listed.preference.as_ref();
            let saved = saved.and_then(|(model, _)| model.as_deref());
            Some(Selected {
                provider: provider.into(),
                model: model.into(),
                secret: listed.connection.secret_id.clone(),
                own: id.is_some() && saved == id,
            })
        });
        let selected: Vec<Selected> = selected.collect();
        let mut access = Self::default();
        if selected.is_empty() {
            return Ok(access);
        }
        access.open(call, mode, selected).await?;
        Ok(access)
    }

    async fn open(
        &mut self,
        call: &Call,
        mode: Mode,
        selected: Vec<Selected>,
    ) -> Result<(), Error> {
        let ids: HashSet<&String> = selected.iter().map(|one| &one.secret).collect();
        let ids: Vec<String> = ids.into_iter().cloned().collect();
        let sql = format!(
            r#"SELECT {SECRET} FROM "secrets" WHERE "id" = ANY($1) AND "userId" = $2 AND "spaceId" IS NULL"#
        );
        let params: [&dyn Param; 2] = [&ids, &call.actor.user_id];
        for row in call.db.rows(&sql, &params).await? {
            let secret = Secret::read(&row)?;
            self.secrets.insert(secret.id.clone(), secret);
        }
        let mut kinds: HashMap<String, Option<&'static str>> = HashMap::new();
        for Selected {
            provider,
            model,
            secret,
            own,
        } in selected
        {
            let kind = match kinds.get(&secret) {
                Some(kind) => *kind,
                None => {
                    let kind = self.kind_of(call, mode, &secret).await?;
                    kinds.insert(secret.clone(), kind);
                    kind
                }
            };
            let slot = Slot { kind, secret };
            if own {
                self.models.entry(provider).or_default().insert(model, slot);
            } else {
                self.providers.insert(provider, slot);
            }
        }
        Ok(())
    }

    async fn kind_of(
        &mut self,
        call: &Call,
        mode: Mode,
        id: &str,
    ) -> Result<Option<&'static str>, Error> {
        let Some(secret) = self.secrets.get(id) else {
            return Ok(None);
        };
        let details: Option<Stored> = match mode {
            Mode::Shown => secret.details(call, "catalog").await?,
            Mode::Runs => secret.stored(call, "selection").await,
        };
        let Some(details) = details else {
            return Ok(None);
        };
        let settings = field(&details, "models");
        if settings.is_truthy() {
            self.settings.insert(id.into(), settings.clone());
        }
        Ok(Some(kind(&details)))
    }

    /// What the model runs on: the connection it was saved with, or else its provider's.
    pub fn slot(&self, provider: &str, model: &str) -> Option<&Slot> {
        let own = self.models.get(provider).and_then(|of| of.get(model));
        own.or_else(|| self.providers.get(provider))
    }

    /// Whether the member has a connection to the provider that something could run on.
    pub fn connects(&self, provider: &str) -> bool {
        let shared = self.providers.get(provider);
        shared.is_some_and(|slot| slot.kind.is_some()) || self.models.contains_key(provider)
    }

    /// The connections of a provider that sign in this way, the provider's own first.
    pub fn of(&self, provider: &str, kind: &str) -> Vec<&str> {
        let models = self.models.get(provider);
        let models = models.into_iter().flat_map(IndexMap::values);
        let slots = self.providers.get(provider).into_iter().chain(models);
        let mut secrets: Vec<&str> = Vec::new();
        for slot in slots.filter(|slot| slot.kind == Some(kind)) {
            if !secrets.contains(&slot.secret.as_str()) {
                secrets.push(&slot.secret);
            }
        }
        secrets
    }

    /// The providers of any of the connections.
    pub fn connected(&self) -> IndexSet<&str> {
        let providers = self.providers.keys().chain(self.models.keys());
        providers.map(String::as_str).collect()
    }

    /// The settings a member gave the model on the connection it runs on.
    pub fn settings(&self, provider: &str, model: &str) -> &Value {
        let slot = self.slot(provider, model);
        let settings = slot.and_then(|slot| self.settings.get(&slot.secret));
        settings.map_or(&Value::Undefined, |settings| settings.at(model))
    }
}
