//! The apps that can be connected. Looking at them also brings the member's connections up to date
//! with what the providers say. Mirrors the catalog in `apps/api/src/routes/connections.ts`.

use futures_util::future::join_all;
use rakazo_connectors::{App, Context, Provider};
use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_core::logging::Level;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use tokio::time::{Instant, timeout_at};

use super::owner::Owner;
use super::providers::not_listed;
use super::sync::{Sync, key, plan};
use super::{COLUMNS, Id, Saved, connected};
use crate::integrations::permits;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::policy::tool_key;

fn shown(id: Id, app: App, is_chat_app: bool) -> Value {
    let mut shown: Object = [
        ("connectorId", Value::from(id.name())),
        ("slug", app.slug.into()),
        ("name", app.name.into()),
        (
            "description",
            app.description.map_or(Value::Undefined, Value::from),
        ),
        ("logo", app.logo.into()),
        ("connected", app.connected.into()),
        ("noAuth", app.no_auth.into()),
    ]
    .into_iter()
    .collect();
    if is_chat_app {
        shown.insert("chatApp", true);
    }
    shown.into()
}

/// What changed on the member's connections, each only if nothing else changed it first.
struct Changes<'a> {
    call: &'a Call,
    connector: &'a str,
}

impl Changes<'_> {
    async fn set(
        &self,
        tx: &Transaction,
        (from, to): (&str, &str),
        ids: Option<&[String]>,
        accounts: Option<&[String]>,
    ) -> Result<u64, Error> {
        let sql = r#"UPDATE "connections" SET "status" = $5, "updatedAt" = $8
            WHERE "spaceId" = $1 AND "userId" = $2 AND "connectorId" = $3 AND "status" = $4
                AND ($6::text[] IS NULL OR "id" = ANY($6)) AND ($7::text[] IS NULL OR "providerRef" = ANY($7))"#;
        let actor = &self.call.actor;
        let now = Timestamp::now();
        let params: [&dyn Param; 8] = [
            &actor.space_id,
            &actor.user_id,
            &self.connector,
            &from,
            &to,
            &ids,
            &accounts,
            &now,
        ];
        Ok(tx.execute(sql, &params).await?)
    }

    /// Answers the connections that got their account, and whether anything changed.
    async fn write(&self, sync: &Sync<'_>, ended: &[String]) -> Result<(Vec<String>, bool), Error> {
        let Call {
            db, actor, caller, ..
        } = self.call;
        let ids = |rows: &[&Saved]| rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
        let (connect, revoke) = (ids(&sync.connect), ids(&sync.revoke));
        let tx = db.begin(Default::default()).await?;
        if !connect.is_empty() {
            // Before the Space's policy, in the order in which a sign-in takes them.
            let sql =
                r#"SELECT "id" FROM "connections" WHERE "id" = ANY($1) ORDER BY "id" FOR UPDATE"#;
            tx.rows(sql, &[&connect]).await?;
        }
        let mut done = Vec::new();
        for row in &sync.connect {
            let keys = [tool_key("app", &row.app)];
            match permits::allow(&tx, actor, caller, &keys).await {
                // It stays pending: finishing the sign-in ends it, and removes the account.
                Err(Error::Client(_)) => continue,
                allowed => allowed?,
            }
            let id = std::slice::from_ref(&row.id);
            if self
                .set(&tx, ("pending", "connected"), Some(id), None)
                .await?
                > 0
            {
                done.push(row.id.clone());
            }
        }
        let mut changed = !done.is_empty();
        if !revoke.is_empty() {
            let revoked = self.set(&tx, ("pending", "revoked"), Some(&revoke), None);
            changed |= revoked.await? > 0;
        }
        if !ended.is_empty() {
            // Their app offers to connect them again.
            let failed = self.set(&tx, ("connected", "error"), None, Some(ended));
            changed |= failed.await? > 0;
        }
        tx.commit().await?;
        Ok((done, changed))
    }
}

/// Finishes sign-ins that were done on a page nobody came back from, and gives up others.
async fn reconcile(
    call: &Call,
    id: Id,
    provider: &Provider,
    context: &Context,
    (apps, ended): (&[String], &[String]),
) -> Result<(), Error> {
    let connector = id.name();
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "connections" AS item
        WHERE item."spaceId" = $1 AND item."userId" = $2 AND item."connectorId" = $3
            AND item."status" IN ('pending', 'connected')
        ORDER BY item."createdAt" DESC, item."id" DESC"#
    );
    let params: [&dyn Param; 3] = [&context.space, &context.user, &connector];
    let rows = call.db.rows(&sql, &params).await?;
    let rows = rows
        .iter()
        .map(Saved::read)
        .collect::<Result<Vec<_>, _>>()?;
    let is_listed = |row: &&Saved| apps.iter().any(|app| key(app) == key(&row.app));
    let rows: Vec<&Saved> = rows.iter().filter(is_listed).collect();
    let accounts = match rows.iter().any(|row| row.status == "pending") {
        true => provider.connected(context).await,
        false => Ok(None),
    };
    let sync = match accounts {
        Ok(accounts) => plan(&rows, apps, Timestamp::now().0, accounts.as_deref()),
        // They wait for the next look rather than for a guess.
        Err(failure) => {
            let message = format!("{connector} signed-in accounts could not be listed");
            let log = &call.services.log;
            log.emit(Level::Warn, &message, Some(&failure), &[]);
            Sync::default()
        }
    };
    if sync.connect.is_empty() && sync.revoke.is_empty() && ended.is_empty() {
        return Ok(());
    }
    let changes = Changes { call, connector };
    let (done, changed) = changes.write(&sync, ended).await?;
    for id in &done {
        connected(call, "connections.catalog", id).await;
    }
    if changed {
        let signals = &call.services.signals;
        signals.space_changed(&context.space, "integrations");
    }
    Ok(())
}

/// The apps of one provider for the member, where it is set up.
pub async fn of_provider(
    call: &Call,
    id: Id,
    query: &str,
    until: Instant,
) -> Result<Vec<App>, Error> {
    let services = &call.services;
    let prepared = services.apps.providers.prepare(services, &call.db, id);
    let Some(provider) = prepared.await?.provider else {
        return Ok(Vec::new());
    };
    let context = Owner::new(&call.actor, None).context(Some(until));
    Ok(provider.catalog(&context, query).await?)
}

/// The apps of all providers that answer by then.
pub async fn of_all(call: &Call, until: Instant) -> Vec<(Id, App)> {
    let mut asked = Vec::new();
    for id in Id::ALL {
        asked.push(async move {
            let apps = timeout_at(until, of_provider(call, id, "", until)).await;
            let apps = apps.ok().and_then(Result::ok).unwrap_or_default();
            apps.into_iter().map(|app| (id, app)).collect::<Vec<_>>()
        });
    }
    join_all(asked).await.into_iter().flatten().collect()
}

async fn listed(call: &Call, id: Id, query: &str) -> Result<Vec<App>, Failure> {
    let services = &call.services;
    let prepared = services.apps.providers.prepare(services, &call.db, id);
    let prepared = prepared.await.map_err(Error::into_failure)?;
    let Some(provider) = prepared.provider else {
        return Ok(Vec::new());
    };
    let context = Owner::new(&call.actor, None).context(None);
    if !trim(query).is_empty() {
        return provider.catalog(&context, query).await;
    }
    let (apps, ended) = tokio::join!(provider.catalog(&context, query), provider.ended(&context));
    let apps = apps?;
    let ended = ended.ok().flatten().unwrap_or_default();
    let connected = apps.iter().filter(|app| app.connected);
    let connected: Vec<String> = connected.map(|app| app.slug.clone()).collect();
    if !connected.is_empty() || !ended.is_empty() {
        let found = (connected.as_slice(), ended.as_slice());
        if let Err(error) = reconcile(call, id, &provider, &context, found).await {
            let message = format!("{} connection reconciliation failed", id.name());
            services.log.error(&message, &error.into_failure(), &[]);
        }
    }
    Ok(apps)
}

pub async fn catalog(call: &Call, input: &Value) -> Result<Value, Error> {
    let query = input.at("query").as_str().unwrap_or_default();
    let named = input.at("connectorId").as_str();
    let named = named.filter(|connector| !connector.is_empty());
    let mut asked = Vec::new();
    for id in Id::ALL {
        if named.is_none_or(|connector| connector == id.name()) {
            asked.push(async move {
                let apps = listed(call, id, query).await.unwrap_or_else(|failure| {
                    not_listed(&call.services.log, id, &failure);
                    Vec::new()
                });
                (id, apps)
            });
        }
    }
    let chat_apps = &call.services.apps.chat;
    let mut catalog = Vec::new();
    for (id, apps) in join_all(asked).await {
        catalog.extend(apps.into_iter().map(|app| {
            let is_chat_app = chat_apps.holds([&app.name, &app.slug]);
            shown(id, app, is_chat_app)
        }));
    }
    Ok(catalog.into())
}
