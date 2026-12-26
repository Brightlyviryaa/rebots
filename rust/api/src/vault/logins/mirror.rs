//! Keeps the logins of a vault in step with what the member's providers list, whenever it is read
//! and never on a timer. Mirrors the second half of `provider-logins-sync.ts`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::try_join_all;
use rakazo_contract::value::Value;
use rakazo_core::dates::instant;
use rakazo_core::js;
use rakazo_core::logging::{Level, inherit};
use rakazo_db::lease::{Lease, assert_held};
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::{Param, Timestamp};
use serde_json::json;

use super::kept::{self, Catalog, Connection};
use super::{COLUMNS, Failed, Login, Pointer, Saved, Unreadable};
use super::{changed, host, opened, origins, read, saved, sites, store, turn};
use crate::auth::audit::{self, Event};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::overrides::Holder;
use crate::vault::items::{Labels, new_name};
use crate::vault::save::Provided;
use crate::vault::values::SEALED;
use crate::vault::{Refusal, Scope};

/// How long what a provider listed counts as current.
const FRESH: i64 = 10 * 60 * 1000;
/// How long a read of the vault waits for a provider, whose answer is then used when it comes.
const WAIT: Duration = Duration::from_secs(3);
const TITLE: usize = 120;

type Lists = HashMap<String, Arc<Catalog>>;

fn is_mirrored(origins: &[String], connection: &Connection) -> bool {
    origins.contains(&connection.origin) && connection.key().is_some()
}

/// Asks each provider whose list is no longer current, then brings the vault in step. One that
/// fails or is late leaves what it listed before in use.
pub async fn refresh(scope: &Scope<'_>) {
    let work = async {
        let call = scope.call;
        let origins = origins(call);
        if origins.is_empty() {
            return Ok(());
        }
        let connections = kept::connections(call).await?;
        let mirrored = connections.iter();
        let mirrored = mirrored.filter(|connection| is_mirrored(&origins, connection));
        let mut lists = Vec::new();
        for connection in mirrored {
            lists.push(async move {
                let list = current(scope, connection).await?;
                Ok::<_, Error>(list.map(|list| (connection.id.clone(), list)))
            });
        }
        let lists = try_join_all(lists).await?.into_iter().flatten().collect();
        in_step(scope, &origins, &connections, &lists).await
    };
    let log = &scope.call.services.log;
    let work = work.map(|done| done.map_err(Error::into_failure));
    log.best_effort("refresh provider logins", work).await;
}

/// What a provider lists, asked again once the last try, answered or not, is old enough.
async fn current(
    scope: &Scope<'_>,
    connection: &Connection,
) -> Result<Option<Arc<Catalog>>, Error> {
    let call = scope.call;
    let known = connection.catalog(call).await?.map(Arc::new);
    let is_stale = known.as_ref().is_none_or(|known| {
        let tried = instant(&known.tried);
        tried.is_some_and(|tried| Timestamp::now().0 - tried >= FRESH)
    });
    if !is_stale {
        return Ok(known);
    }
    let reading = read(call, connection);
    tokio::pin!(reading);
    match tokio::time::timeout(WAIT, &mut reading).await {
        Ok(Ok(listed)) => return Ok(Some(listed)),
        Ok(Err(failed)) => {
            let message = "credential provider list kept";
            let failure = failed.into_failure();
            let log = &call.services.log;
            log.emit(Level::Info, message, Some(&failure), &[]);
        }
        Err(_) => {
            let (call, asked) = (call.clone(), scope.asked);
            let reading = read(&call, connection);
            let late = async move {
                let scope = Scope::new(&call, asked);
                let work = async {
                    reading.await.map_err(Failed::into_failure)?;
                    mirror(&scope).await.map_err(Error::into_failure)
                };
                let log = &call.services.log;
                log.best_effort("mirror late provider list", work).await;
            };
            scope.call.services.signals.tasks.spawn(inherit(late));
        }
    }
    Ok(known)
}

/// Brings the vault in step with what the providers listed last, without asking them.
pub async fn mirror(scope: &Scope<'_>) -> Result<(), Error> {
    let origins = origins(scope.call);
    let (connections, lists) = known(scope.call, &origins).await?;
    in_step(scope, &origins, &connections, &lists).await
}

async fn known(call: &Call, origins: &[String]) -> Result<(Vec<Connection>, Lists), Error> {
    let connections = kept::connections(call).await?;
    let mut lists = Lists::new();
    for connection in &connections {
        if is_mirrored(origins, connection)
            && let Some(list) = connection.catalog(call).await?
        {
            lists.insert(connection.id.clone(), Arc::new(list));
        }
    }
    Ok((connections, lists))
}

/// The lists a vault is to be in step with.
struct Plan<'a> {
    connections: Vec<&'a str>,
    lists: Vec<(&'a str, &'a [Value])>,
    /// Names all of that.
    mark: String,
}

impl<'a> Plan<'a> {
    fn new(origins: &[String], connections: &'a [Connection], lists: &'a Lists) -> Self {
        let mut listed = Vec::new();
        let mut named = Vec::new();
        for connection in connections {
            let id = connection.id.as_str();
            let list = lists.get(id).filter(|_| is_mirrored(origins, connection));
            let list = list.and_then(|list| {
                let synced = list.synced.as_deref().filter(|at| !at.is_empty())?;
                Some((synced, list.items.as_slice()))
            });
            named.push((id, list.map(|(synced, _)| synced)));
            listed.extend(list.map(|(_, items)| (id, items)));
        }
        named.sort_by_key(|(id, synced)| format!("{id},{}", synced.unwrap_or_default()));
        Self {
            connections: connections.iter().map(|one| one.id.as_str()).collect(),
            lists: listed,
            mark: json!(named).to_string(),
        }
    }
}

/// Changes the vault only when what it is to be in step with changed since it last was, one process
/// at a time. The lists are read again then, so that older ones never undo what newer ones did. One
/// that was read just before its provider was disconnected may bring its logins back, but the mark
/// names it, so the next read of the vault removes them.
async fn in_step(
    scope: &Scope<'_>,
    origins: &[String],
    connections: &[Connection],
    lists: &Lists,
) -> Result<(), Error> {
    let call = scope.call;
    // Settled once, so that all of it is about one vault even when the Space changes its own.
    let holder = scope.holder(&call.db).await?;
    let own = (holder == Holder::Space).then_some(call.actor.space_id.as_str());
    let marked = kept::mark(call, own).await?;
    let is_new = marked.is_none() && connections.is_empty();
    if is_new || marked == Some(Plan::new(origins, connections, lists).mark) {
        return Ok(());
    }
    let user = &call.actor.user_id;
    let key = format!(
        "credential-provider-mirror:{user}:{}",
        own.unwrap_or("account")
    );
    let lease = turn(call, &key).await?;
    let work = Box::pin(step(call, holder, own, origins, &lease));
    let done = lease.run(work).await;
    lease.release().await;
    if done?? {
        changed(call);
    }
    Ok(())
}

async fn step(
    call: &Call,
    holder: Holder,
    own: Option<&str>,
    origins: &[String],
    lease: &Lease,
) -> Result<bool, Error> {
    let (connections, lists) = known(call, origins).await?;
    let plan = Plan::new(origins, &connections, &lists);
    // Another process may have done it while this one waited.
    if kept::mark(call, own).await?.as_ref() == Some(&plan.mark) {
        return Ok(false);
    }
    let work = Mirror {
        scope: &Scope::new(call, Some(holder)),
        lease,
    };
    let changed = work.run(&plan).await?;
    kept::set_mark(call, own, &plan.mark, lease).await?;
    Ok(changed)
}

struct Mirror<'a> {
    scope: &'a Scope<'a>,
    lease: &'a Lease,
}

impl Mirror<'_> {
    /// Gives each item of a list a login, and each login the fields its item has. A login that came
    /// from a list goes with its item. One a person saved keeps its name, site and note, and stays
    /// when its item goes, where it fills nothing. Those of a connection that is there but not in
    /// use now are left as they are.
    async fn run(&self, plan: &Plan<'_>) -> Result<bool, Error> {
        let call = self.scope.call;
        let mut covered: HashSet<(String, String)> = HashSet::new();
        let mut changed = false;
        let saved = saved(self.scope, None).await?;
        for login in opened(call, saved, Unreadable::Fail).await? {
            let connection = login.pointer.connection.as_str();
            let list = plan.lists.iter().find(|(id, _)| *id == connection);
            if list.is_none() && plan.connections.contains(&connection) {
                continue;
            }
            let mut items = list.map_or(&[][..], |(_, items)| items).iter();
            let item = items.find(|item| item.at("id").as_str() == Some(&login.pointer.item));
            if login.pointer.is_listed
                && !item.is_some_and(|item| sites(item).contains(&login.origin))
            {
                if forget_one(self.scope, &login, Some(self.lease)).await? {
                    changed = true;
                    self.tell("credential.deleted", connection, &login.name)
                        .await;
                }
                continue;
            }
            let Some(item) = item else {
                continue;
            };
            covered.insert((login.pointer.connection.clone(), login.pointer.item.clone()));
            let wanted = Pointer {
                is_listed: login.pointer.is_listed,
                ..Pointer::at(connection, item)
            };
            // One the person saved meanwhile waits for the next time.
            if wanted != login.pointer
                && self
                    .save(&login.name, &login.origin, &wanted, Some(&login), None)
                    .await?
            {
                changed = true;
                self.tell("credential.changed", connection, &login.name)
                    .await;
            }
        }
        for (connection, items) in &plan.lists {
            for item in *items {
                let pointer = Pointer {
                    is_listed: true,
                    ..Pointer::at(connection, item)
                };
                let key = (pointer.connection.clone(), pointer.item.clone());
                let site = sites(item).into_iter().next();
                let Some(site) = site.filter(|_| !covered.contains(&key)) else {
                    continue;
                };
                let title = js::trim(item.at("title").as_str().unwrap_or_default());
                let title = match js::prefix(title, TITLE) {
                    "" => host(&site),
                    title => title.to_owned(),
                };
                let name = new_name(self.scope, &title, "login").await?;
                let title = Some(title.as_str());
                if self.save(&name, &site, &pointer, None, title).await? {
                    changed = true;
                    self.tell("credential.created", connection, &name).await;
                }
            }
        }
        Ok(changed)
    }

    /// Saves one login. What is refused, as in a full vault, waits for the next time.
    async fn save(
        &self,
        name: &str,
        origin: &str,
        pointer: &Pointer,
        over: Option<&Login>,
        title: Option<&str>,
    ) -> Result<bool, Error> {
        let labels = Labels {
            title,
            ..Labels::default()
        };
        let by = Provided {
            over,
            lease: Some(self.lease),
        };
        let refusal = match store(self.scope, name, origin, pointer, &labels, by).await {
            Ok(_) => return Ok(true),
            Err(refusal) => refusal,
        };
        let name = match &refusal {
            Refusal::Full => "VaultFullError",
            Refusal::NotInUse => "SpaceVaultNotInUseError",
            Refusal::Given(_) => "VaultItemRefusedError",
            Refusal::Taken => "SecretAlreadySavedError",
            _ => return Err(refusal.into_error()),
        };
        let fields = [("errorName", name.into())];
        let log = &self.scope.call.services.log;
        log.warn("provider login not mirrored", &fields);
        Ok(false)
    }

    async fn tell(&self, what: &'static str, connection: &str, name: &str) {
        let metadata = json!({
            "procedure": "credentialProviders.mirror",
            "kind": "credential_provider_login",
            "connectionId": connection,
            "name": name,
        });
        record(self.scope.call, what, metadata).await;
    }
}

/// Records a change of what a member's providers fill.
pub async fn record(call: &Call, name: &'static str, metadata: serde_json::Value) {
    let event = Event {
        name,
        metadata: metadata.as_object().cloned().unwrap_or_default(),
    };
    let services = &call.services;
    audit::record(
        &services.db,
        &services.log,
        &call.actor,
        &call.caller,
        &event,
    )
    .await;
}

/// Removes a login while it is still what was read.
async fn forget_one(
    scope: &Scope<'_>,
    login: &Login,
    lease: Option<&Lease>,
) -> Result<bool, Error> {
    let tx = scope.call.db.begin(Options::default()).await?;
    if let Some(lease) = lease {
        assert_held(&tx, lease.key(), lease.fence(), Duration::ZERO).await?;
    }
    scope.lock(&tx).await?;
    let sql = r#"DELETE FROM "vault_credentials" WHERE "id" = $1 AND "ciphertext" = $2 AND "userId" = $3"#;
    let params: [&dyn Param; 3] = [&login.id, &login.stored, &scope.call.actor.user_id];
    let removed = tx.execute(sql, &params).await? > 0;
    tx.commit().await?;
    Ok(removed)
}

/// Removes, from every vault of the member, the logins that came from a provider's list. Those the
/// member saved stay and fill nothing.
pub async fn forget(call: &Call, connection: &str) -> Result<(), Error> {
    let sql = format!(r#"SELECT {SEALED}, {COLUMNS} FROM "vault_credentials" WHERE "userId" = $1"#);
    let rows = call.db.rows(&sql, &[&call.actor.user_id]).await?;
    let saved = rows.iter().map(|row| Saved::read(call, row));
    let saved = saved.collect::<Result<Vec<_>, _>>()?.into_iter().flatten();
    let mut removed = false;
    let scope = Scope::new(call, None);
    for login in opened(call, saved.collect(), Unreadable::Report).await? {
        if login.pointer.connection == connection && login.pointer.is_listed {
            removed |= forget_one(&scope, &login, None).await?;
        }
    }
    if removed {
        changed(call);
    }
    Ok(())
}
