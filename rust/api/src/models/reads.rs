//! What one request reads of a member's connections. Each secret is opened once, whatever number of
//! models it is asked about, and nothing is kept for the next request. Mirrors `CatalogReads` in
//! `packages/adapters/src/runtime/pi/models/pi-live-catalog.ts` with what uses it.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex};

use rakazo_core::locks::hold;
use rakazo_core::logging::inherit;
use rakazo_core::sealed::digest;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};
use tokio::sync::OnceCell;

use super::access::runs_with;
use super::catalog::{CODEX, canonical, list_url, usable};
use super::display::{Secret, secret};
use super::entry::{Said, key};
use super::live::Asked;
use super::outside::{Asker, OfAccount, by_account, by_key};
use super::refresh::{account, credential, expires, renew_soon};
use super::secret::{CLI, KEY, Stored, enabled, field, kind, open, parse};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Answers by what they are about, each found once.
struct Memo<T>(Mutex<HashMap<String, Arc<OnceCell<T>>>>);

impl<T> Default for Memo<T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<T: Clone> Memo<T> {
    async fn read<F>(&self, about: &str, find: impl FnOnce() -> F) -> Result<T, Error>
    where
        F: Future<Output = Result<T, Error>>,
    {
        let cell = hold(&self.0).entry(about.to_owned()).or_default().clone();
        cell.get_or_try_init(find).await.cloned()
    }
}

pub struct Reads<'a> {
    pub call: &'a Call,
    pub(super) asker: Asker,
    rows: Memo<Option<Arc<Secret>>>,
    stored: Memo<Option<Arc<Stored>>>,
    shown: Memo<Option<Arc<Stored>>>,
    selections: OnceCell<HashSet<String>>,
}

impl<'a> Reads<'a> {
    pub fn new(call: &'a Call) -> Self {
        Self {
            call,
            asker: Asker::of(call),
            rows: Memo::default(),
            stored: Memo::default(),
            shown: Memo::default(),
            selections: OnceCell::new(),
        }
    }

    async fn row(&self, id: &str) -> Result<Option<Arc<Secret>>, Error> {
        let find = || async { Ok(secret(self.call, id).await?.map(Arc::new)) };
        self.rows.read(id, find).await
    }

    /// What a connection's secret holds, or nothing when it is gone or cannot be read.
    pub async fn stored(&self, id: &str) -> Result<Option<Arc<Stored>>, Error> {
        let find = || async {
            let Some(secret) = self.row(id).await? else {
                return Ok(None);
            };
            let stored = secret.stored(self.call, "selection").await;
            Ok(stored.map(Arc::new))
        };
        self.stored.read(id, find).await
    }

    /// What is shown of a connection.
    pub async fn shown(&self, id: &str) -> Result<Option<Arc<Stored>>, Error> {
        let find = || async {
            let Some(secret) = self.row(id).await? else {
                return Ok(None);
            };
            let shown = secret.details(self.call, "catalog").await?;
            Ok(shown.map(Arc::new))
        };
        self.shown.read(id, find).await
    }

    /// Every model the member picked somewhere, so that none disappears from a picker while it is
    /// still in use.
    pub async fn selections(&self) -> Result<&HashSet<String>, Error> {
        let find = || selections(self.call);
        self.selections.get_or_try_init(find).await
    }

    /// Whether the provider lists the model for the key of this connection.
    pub async fn key_lists(&self, id: &str, provider: &str, model: &str) -> Result<bool, Error> {
        let provider = canonical(provider);
        let services = &self.call.services;
        let listed = services.outside.lists && list_url(provider).is_some();
        let catalog = &services.site.models.catalog;
        if !listed || catalog.live(provider, model, &Said::default()).is_none() {
            return Ok(false);
        }
        let Some(secret) = self.row(id).await? else {
            return Ok(false);
        };
        let Some(listed) = of_key(&self.asker, provider, &secret).await else {
            return Ok(false);
        };
        if listed.iter().any(|listed| listed == model) {
            return Ok(true);
        }
        Ok(self.selections().await?.contains(&key(provider, model)))
    }

    /// Whether the ChatGPT account of this sign-in can call the model.
    pub async fn account_lists(&self, id: &str, stored: &Stored, model: &str) -> bool {
        let listed = of_account(&self.asker, id, stored, false).await;
        listed.is_some_and(|listed| listed.iter().any(|listed| listed.id == model))
    }

    /// Whether the provider lists the model for this connection now. `accounts` also asks what the
    /// ChatGPT account of a sign-in can call.
    pub async fn lists(
        &self,
        id: &str,
        provider: &str,
        model: &str,
        accounts: bool,
    ) -> Result<bool, Error> {
        if self.key_lists(id, provider, model).await? {
            return Ok(true);
        }
        let catalog = &self.call.services.site.models.catalog;
        let live = accounts && canonical(provider) == CODEX;
        if !live || catalog.live(provider, model, &Said::default()).is_none() {
            return Ok(false);
        }
        let Some(stored) = self.stored(id).await? else {
            return Ok(false);
        };
        Ok(self.account_lists(id, &stored, model).await)
    }

    /// Whether the connection may call the model; nothing when it cannot be read.
    pub async fn may_call(
        &self,
        id: &str,
        provider: &str,
        model: &str,
    ) -> Result<Option<bool>, Error> {
        let Some(stored) = self.stored(id).await? else {
            return Ok(None);
        };
        let kind = kind(&stored);
        if kind == CLI {
            let offered = enabled(&stored).unwrap_or_default();
            let model = usable(Some(model));
            return Ok(Some(offered.iter().any(|id| Some(id.as_str()) == model)));
        }
        let may = runs_with(provider, model, Some(kind), None)
            || self.account_lists(id, &stored, model).await;
        Ok(Some(may))
    }
}

/// What the provider lists for a key. The secret is only opened to ask, and what is kept is known
/// by a digest of how it is stored.
pub async fn of_key(asker: &Asker, provider: &str, secret: &Secret) -> Option<Arc<Vec<String>>> {
    let outside = &asker.services.outside;
    if !outside.lists || list_url(provider).is_none() {
        return None;
    }
    let version = digest(&secret.sealed);
    let about = format!("{provider}:{}:{version}", secret.id);
    let ask = || {
        let (asker, provider) = (asker.clone(), provider.to_owned());
        let (sealed, id) = (secret.sealed.clone(), secret.id.clone());
        inherit(async move {
            let services = &asker.services;
            let opened = open(services, &sealed, &id, "probe").await.ok();
            let stored = opened.and_then(|plain| parse(&services.contract, &plain).ok());
            let stored = stored.filter(|stored| kind(stored) == KEY);
            match stored.as_ref().and_then(|it| field(it, "key").as_str()) {
                Some(key) => by_key(&asker, &provider, key).await,
                None => Asked::Failed,
            }
        })
    };
    let tasks = &asker.services.signals.tasks;
    outside.by_key.read(tasks, about, ask).await
}

/// What the ChatGPT account of a sign-in can call. Only a run may use what renews a sign-in, so one
/// that ended is not asked with; `renews` has it renewed for the next time.
pub async fn of_account(
    asker: &Asker,
    id: &str,
    stored: &Stored,
    renews: bool,
) -> Option<Arc<Vec<OfAccount>>> {
    let services = &asker.services;
    let credential = credential(stored).filter(|_| services.outside.lists)?;
    let account = account(credential)?;
    let about = format!("{}:{account}", asker.actor.user_id);
    let ask = || {
        let token = credential.at("access").as_str().unwrap_or_default();
        let token = (expires(credential) > Timestamp::now().0 as f64).then(|| token.to_owned());
        if token.is_none() && renews {
            renew_soon(asker, id, CODEX);
        }
        let asker = asker.clone();
        inherit(async move {
            match token.filter(|token| !token.is_empty()) {
                Some(token) => by_account(&asker, &account, &token).await,
                None => Asked::Not,
            }
        })
    };
    let tasks = &services.signals.tasks;
    services.outside.by_account.read(tasks, about, ask).await
}

async fn selections(call: &Call) -> Result<HashSet<String>, Error> {
    let sql = r#"SELECT credential."provider", preference."modelId"
            FROM "user_model_credentials" AS credential JOIN "user_model_preferences" AS preference
                ON preference."credentialId" = credential."id" AND preference."userId" = credential."userId"
            WHERE credential."userId" = $1 AND preference."modelId" <> ''
        UNION SELECT "modelProvider", "modelId" FROM "bots" WHERE "userId" = $1
        UNION SELECT "modelProvider", "modelId" FROM "routines" WHERE "userId" = $1
        UNION SELECT "provider", "modelId" FROM "user_model_role_choices"
            WHERE "userId" = $1 AND "role" NOT IN ('image', 'video')
        UNION SELECT "provider", "modelId" FROM "space_model_role_choices" AS choice
            WHERE "userId" = $1 AND "role" NOT IN ('image', 'video')
                AND EXISTS (SELECT 1 FROM "space_setting_overrides" AS own
                    WHERE own."spaceId" = choice."spaceId" AND own."userId" = $1 AND own."setting" = 'models')
        UNION SELECT "defaultModelProvider", "defaultModelId" FROM "deployment_settings""#;
    let params: [&dyn Param; 1] = [&call.actor.user_id];
    let mut selections = HashSet::new();
    for row in call.db.rows(sql, &params).await? {
        let provider: Option<&str> = row.try_get(0)?;
        let model: Option<&str> = row.try_get(1)?;
        if let Some((provider, model)) = provider.zip(model) {
            selections.insert(key(canonical(provider), model));
        }
    }
    Ok(selections)
}
