//! Whether the accounts that an organization shares still work. Mirrors `organizationHealth` in
//! `apps/api/src/routes/connections.ts` and `loadOrganizationReconnectCheck` in
//! `packages/adapters/src/integrations/connection-context.ts`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use rakazo_connectors::{Context, Provider};
use rakazo_core::failure::Failure;
use rakazo_core::fetch::LATE;
use rakazo_core::js::json_text;
use rakazo_core::locks::hold;
use serde_json::json;
use tokio::sync::OnceCell;
use tokio::time::{Instant, timeout_at};

use super::owner::Owner;
use super::{Id, Saved};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// How long a provider may take before the connections are shown without it.
const DEADLINE: Duration = Duration::from_secs(4);
/// How long an answer holds, which every client that hears of the same change shares.
const FRESH: Duration = Duration::from_secs(30);
const MOST: usize = 1_000;

/// The accounts a provider names, either those that work or those that do not.
pub struct Check {
    accounts: HashSet<String>,
    do_work: bool,
}

impl Check {
    pub async fn ask(provider: Option<&Provider>, context: &Context) -> Result<Self, Failure> {
        let Some(provider) = provider else {
            return Ok(Self {
                accounts: HashSet::new(),
                do_work: false,
            });
        };
        if let Some(working) = provider.connected(context).await? {
            return Ok(Self {
                accounts: working.into_iter().collect(),
                do_work: true,
            });
        }
        let ended = provider.ended(context).await?.unwrap_or_default();
        Ok(Self {
            accounts: ended.into_iter().collect(),
            do_work: false,
        })
    }

    /// Whether this connection needs a new sign-in. One without an account may need none at all.
    pub fn has_ended(&self, row: &Saved) -> bool {
        let account = row.own_account();
        account.is_some_and(|account| self.accounts.contains(account) != self.do_work)
    }
}

type Shared = Arc<OnceCell<Option<Arc<Check>>>>;

/// The last answers, by what was asked about.
#[derive(Default)]
pub struct Checks(Mutex<IndexMap<String, (Instant, Shared)>>);

impl Checks {
    fn of(&self, key: String) -> Shared {
        let mut checks = hold(&self.0);
        let now = Instant::now();
        if let Some((until, check)) = checks.get(&key)
            && *until > now
        {
            return check.clone();
        }
        checks.shift_remove(&key);
        let check = Shared::default();
        checks.insert(key, (now + FRESH, check.clone()));
        if checks.len() > MOST {
            checks.shift_remove_index(0);
        }
        check
    }
}

/// What the provider says about these connections, if it says it in time.
pub async fn of(call: &Call, connector: &str, rows: &[&Saved]) -> Option<Arc<Check>> {
    let id = Id::of(connector)?;
    let organization = rows.first()?.organization.as_deref()?;
    // A connection that changed is looked at again, even one that kept its account.
    let version = |row: &&Saved| format!("{}:{}", row.id, row.updated.0);
    let mut versions: Vec<_> = rows.iter().map(version).collect();
    versions.sort_unstable();
    let key = json_text(&json!([organization, connector, versions]));
    let services = &call.services;
    let check = services.apps.health.of(key);
    let ask = async || {
        let until = Instant::now() + DEADLINE;
        let asked = async {
            let prepared = services.apps.providers.prepare(services, &call.db, id);
            let prepared = prepared.await.map_err(Error::into_failure)?;
            let owner = Owner::new(&call.actor, Some(organization));
            let context = owner.context(Some(until));
            Check::ask(prepared.provider.as_ref(), &context).await
        };
        let asked = async {
            let late = |_| Failure::named(LATE, "The operation was aborted due to timeout");
            timeout_at(until, asked).await.map_err(late)?
        };
        let label = "check organization app sign-ins";
        services.log.best_effort(label, asked).await.map(Arc::new)
    };
    check.get_or_init(ask).await.clone()
}
