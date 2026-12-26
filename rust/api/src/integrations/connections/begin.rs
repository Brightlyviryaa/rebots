//! Begins to connect an app: a row for the sign-in, the provider's page, and what is known of it
//! saved on that row, unless something else took it meanwhile. Mirrors `beginConnection` in
//! `apps/api/src/integrations/connection-flows.ts`.

use rakazo_connectors::{Begun, NO_SIGN_IN, Provider};
use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::{length, prefix, trim, trim_end};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param, Timestamp};
use serde_json::json;
use tokio::time::Instant;
use url::Url;
use uuid::Uuid;

use super::cleanup::{Leftover, backup};
use super::hosted::{self, unfinished};
use super::owner::{HELD, Owner, Scope, lock};
use super::providers::Id;
use super::{COLUMNS, Saved, announce, connected, name_taken, not_set_up, require_organization};
use crate::integrations::apps::featured;
use crate::integrations::permits;
use crate::organizations;
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};
use crate::spaces::policy::tool_key;

/// The longest name of a connection.
const LONGEST_NAME: usize = 80;

pub struct Asked<'a> {
    pub connector: Option<&'a str>,
    pub app: &'a str,
    pub name: &'a str,
}

/// One try to connect an app.
struct Attempt<'a> {
    call: &'a Call,
    provider: Provider,
    scope: Scope,
    /// Its row stays its own until it is revoked or a later attempt takes it.
    id: String,
    since: Instant,
    /// The connection to sign in anew, in place of a new one.
    again: Option<&'a Saved>,
}

/// The first of an app's rows that a new attempt can take, unless one is in use.
fn reusable(rows: &[Saved]) -> Option<&Saved> {
    let is = |row: &Saved, one: &str, other: &str| row.status == one || row.status == other;
    if rows.iter().any(|row| is(row, "connected", "pending")) {
        return None;
    }
    rows.iter().find(|row| is(row, "revoked", "error"))
}

fn label(name: &str, app: &str, number: usize) -> String {
    let suffix = format!(" {number}");
    let name = Some(trim(name)).filter(|name| !name.is_empty());
    let kept = prefix(name.unwrap_or(trim(app)), LONGEST_NAME - length(&suffix));
    format!("{}{suffix}", trim_end(kept))
}

impl Attempt<'_> {
    fn log(&self, row: Option<&str>, outcome: &str) {
        let mut fields = Vec::new();
        fields.extend(row.map(|row| ("connection.id", row.into())));
        fields.push(("connection.attempt_id", self.id.as_str().into()));
        let app = featured(&self.scope.app);
        fields.extend(app.map(|app| ("connection.app", app.into())));
        fields.push(("connection.setup_outcome", outcome.into()));
        let took = u64::try_from(self.since.elapsed().as_millis()).unwrap_or(u64::MAX);
        fields.push(("connection.elapsed_ms", took.into()));
        let log = &self.call.services.log;
        log.info("tool connection setup", &fields);
    }

    fn organization(&self) -> Option<&str> {
        self.scope.owner.organization.as_deref()
    }

    /// Whether the provider's page will not say which account it made.
    fn is_hosted(&self) -> bool {
        self.organization().is_some() && self.provider.is_hosted()
    }

    /// Refuses who does not manage the organization any more, or one that is being deleted, which
    /// it cannot be until the transaction ends.
    async fn hold_organization(&self, tx: &Transaction) -> Result<(), Error> {
        if let Some(organization) = self.organization() {
            organizations::lock(tx, &format!("organization-spaces:{organization}")).await?;
            require_organization(tx, &self.call.actor, Some(organization)).await?;
        }
        Ok(())
    }

    /// A name that no other connection of the organization has.
    async fn free_name(
        &self,
        tx: &Transaction,
        organization: &str,
        wanted: &str,
        reused: Option<&Saved>,
    ) -> Result<String, Error> {
        lock(tx, "organization-connection-label", organization).await?;
        let sql = r#"SELECT "displayName" FROM "connections"
            WHERE "organizationId" = $1 AND "status" <> 'revoked' AND "id" IS DISTINCT FROM $2"#;
        let reused = reused.map(|row| row.id.as_str());
        let taken = tx.rows(sql, &[&organization, &reused]).await?;
        let taken = taken.iter().map(|row| row.try_get::<_, &str>(0));
        let taken = taken.map(|name| Ok(name?.to_lowercase()));
        let taken = taken.collect::<Result<Vec<_>, Error>>()?;
        let mut name = wanted.to_owned();
        let mut number = 2;
        while taken.contains(&name.to_lowercase()) {
            name = label(wanted, &self.scope.app, number);
            number += 1;
        }
        Ok(name)
    }

    /// The row for this attempt. Complete and revoke hold the same lock while they ask the
    /// provider, so that one that ends all accounts of the app misses no new row.
    async fn reserve(&self, wanted: &str) -> Result<Saved, Error> {
        let Self { call, scope, .. } = self;
        let held = scope.begin(&call.services, &call.db, HELD).await?;
        let tx = &held.tx;
        scope.lock(tx).await?;
        if let Some(organization) = self.organization() {
            require_organization(tx, &call.actor, Some(organization)).await?;
        }
        let latest = r#"true ORDER BY item."updatedAt" DESC, item."id" DESC"#;
        let rows = scope.rows(tx, COLUMNS, latest, &[]).await?;
        let rows = rows
            .iter()
            .map(Saved::read)
            .collect::<Result<Vec<_>, _>>()?;
        if self.is_hosted() {
            for row in rows.iter().filter(|row| row.status == "pending") {
                let expired =
                    hosted::expire(&call.services, tx, &self.provider, scope, row).await?;
                expired.ok_or_else(unfinished)?;
            }
        }
        // A sign-in that was given up can still be finished on its page. Its row stays until this
        // attempt looked what it left.
        let reused = reusable(&rows).filter(|_| !self.is_hosted());
        let mut name = wanted.to_owned();
        if let Some(organization) = self.organization() {
            self.hold_organization(tx).await?;
            name = self.free_name(tx, organization, wanted, reused).await?;
        }
        let metadata = json!({ "attempt": self.id });
        let now = Timestamp::now();
        let row = match reused {
            Some(row) => {
                let sql = format!(
                    r#"UPDATE "connections" AS item SET "displayName" = $2, "status" = 'pending',
                        "providerRef" = NULL, "metadata" = $3, "updatedAt" = $4
                    WHERE item."id" = $1 RETURNING {COLUMNS}"#
                );
                let params: [&dyn Param; 4] = [&row.id, &Name(&name), &metadata, &now];
                tx.first(&sql, &params).await?
            }
            None => {
                let sql = format!(
                    r#"INSERT INTO "connections" AS item ("id", "spaceId", "userId", "organizationId",
                        "connectorId", "provider", "displayName", "status", "metadata", "createdAt", "updatedAt")
                    VALUES ($1, $2, $3, $4, $5, $6, $7, 'pending', $8, $9, $9) RETURNING {COLUMNS}"#
                );
                let Owner {
                    space,
                    user,
                    organization,
                } = &scope.owner;
                let own = |id| organization.is_none().then_some(id);
                let (space, user) = (own(space.as_str()), own(user.as_str()));
                let params: [&dyn Param; 9] = [
                    &row_id::create()?,
                    &space,
                    &user,
                    organization,
                    &scope.connector,
                    &scope.app,
                    &Name(&name),
                    &metadata,
                    &now,
                ];
                tx.first(&sql, &params).await?
            }
        };
        let row = Saved::read(&row.ok_or(Error::Missing)?)?;
        held.commit().await?;
        Ok(row)
    }

    /// Marks the row failed as long as nothing is saved on it. One that has a sign-in keeps it:
    /// a later attempt that took it would lose that.
    async fn fail(&self, row: &Saved) {
        if self.again.is_some() {
            return;
        }
        let owns = self.scope.owner.owns();
        let sql = format!(
            r#"UPDATE "connections" AS item SET "status" = 'error', "updatedAt" = $5
            WHERE {owns} AND item."id" = $3 AND item."status" = 'pending' AND item."metadata" = $4"#
        );
        let (place, person) = self.scope.owner.params();
        let metadata = json!({ "attempt": self.id });
        let now = Timestamp::now();
        let params: [&dyn Param; 5] = [&place, &person, &row.id, &metadata, &now];
        if let Err(error) = self.call.db.execute(&sql, &params).await {
            let log = &self.call.services.log;
            let message = "connections.begin could not mark its connection failed";
            let fields = [("connectionId", row.id.as_str().into())];
            let failure = Failure::from(error);
            log.emit(
                rakazo_core::logging::Level::Warn,
                message,
                Some(&failure),
                &fields,
            );
        }
    }

    /// Why the provider began no sign-in, as the caller reads it.
    fn refused(&self, row: &Saved, failure: Failure) -> Error {
        if !failure.is(NO_SIGN_IN) {
            return failure.into();
        }
        let why = failure.cause.as_ref().map(|why| why.message.as_str());
        let fields = [
            ("connectorId", row.connector.as_str().into()),
            ("provider", self.scope.app.as_str().into()),
            ("reason", why.unwrap_or("undefined").into()),
        ];
        let log = &self.call.services.log;
        log.warn("connections.begin app has no usable auth config", &fields);
        Refused::new("CONNECTOR_AUTH_UNAVAILABLE", 400, failure.message).into()
    }

    /// What has to be known before an organization gets a page that will not say which account it
    /// made: which there are, once what earlier pages left is gone.
    async fn before(
        &self,
        tx: &Transaction,
        row: &Saved,
        begun: &Begun,
    ) -> Result<Vec<String>, Error> {
        let Self {
            call,
            provider,
            scope,
            ..
        } = self;
        let pending = r#"item."status" = 'pending' AND item."id" <> $5 LIMIT 1"#;
        let pending = scope.rows(tx, "1", pending, &[&row.id]).await?;
        if !pending.is_empty() {
            return Err(unfinished());
        }
        let ends = begun.expires_at.as_deref();
        if ends.and_then(rakazo_core::dates::instant).is_none() {
            let message = "The sign-in link has no expiration.";
            return Err(ClientError::new(Kind::ServiceUnavailable, message).into());
        }
        let revoked = r#"item."status" = 'revoked' AND lower(item."providerRef") = lower($4)"#;
        for row in scope.rows(tx, COLUMNS, revoked, &[]).await? {
            let row = Saved::read(&row)?;
            if !hosted::settle(&call.services, tx, provider, scope, &row).await? {
                let message = "The previous sign-in could not be verified.";
                return Err(ClientError::new(Kind::Conflict, message).into());
            }
        }
        let context = scope.owner.context(None);
        Ok(provider.accounts(&context, &scope.app).await?)
    }

    /// Saves the sign-in on its row, unless a revoke or a later attempt took that meanwhile.
    /// Whatever is left at the provider then gets a job in the same transaction.
    async fn save(
        &self,
        row: &Saved,
        begun: &Begun,
        (replaced, leftover): (Option<&Leftover>, Option<&Leftover>),
    ) -> Result<bool, Error> {
        let Self { call, scope, .. } = self;
        let held = scope.begin(&call.services, &call.db, HELD).await?;
        let tx = &held.tx;
        scope.lock(tx).await?;
        if let Some(organization) = self.organization() {
            require_organization(tx, &call.actor, Some(organization)).await?;
        }
        let mut metadata = json!({ "state": begun.state, "attempt": self.id });
        if self.is_hosted() && begun.is_pending() {
            let before = Box::pin(self.before(tx, row, begun)).await?;
            if let Some(metadata) = metadata.as_object_mut() {
                metadata.insert("priorAccountIds".into(), before.into());
                metadata.insert("expiresAt".into(), begun.expires_at.clone().into());
            }
        }
        // Whoever deletes the organization may have begun while the provider was asked.
        self.hold_organization(tx).await?;
        let is_own = match self.again {
            Some(_) => r#"item."status" = $8 AND item."updatedAt" = $9"#,
            None => r#"item."status" = 'pending' AND item."metadata" = $8"#,
        };
        let sql = format!(
            r#"UPDATE "connections" AS item
            SET "status" = $4, "providerRef" = $5, "metadata" = $6, "updatedAt" = $7
            WHERE {} AND item."id" = $3 AND {is_own}"#,
            scope.owner.owns()
        );
        let status = match begun.is_pending() {
            true => "pending",
            false => "connected",
        };
        let state = Some(begun.state.as_str()).filter(|state| !state.is_empty());
        let (place, person) = scope.owner.params();
        let now = Timestamp::now();
        let unsaved = json!({ "attempt": self.id });
        let mut params: Vec<&dyn Param> =
            vec![&place, &person, &row.id, &status, &state, &metadata, &now];
        match self.again {
            Some(again) => params.extend([&again.status as &dyn Param, &again.updated]),
            None => params.push(&unsaved),
        }
        let is_saved = tx.execute(&sql, &params).await? > 0;
        if is_saved {
            let keys = [tool_key("app", &scope.app)];
            permits::allow(tx, &call.actor, &call.caller, &keys).await?;
        }
        let left = if is_saved { replaced } else { leftover };
        if let Some(left) = left {
            left.record(tx, backup()).await?;
        }
        held.commit().await?;
        Ok(is_saved)
    }
}

/// Every sign-in to an app starts here, of a member or of an organization, the first one and those
/// that follow.
pub async fn begin(
    call: &Call,
    asked: Asked<'_>,
    organization: Option<&str>,
    again: Option<&Saved>,
) -> Result<Value, Error> {
    let keys = [tool_key("app", asked.app)];
    permits::assert_tool(&call.db, &call.actor, &keys).await?;
    let connector = asked.connector.unwrap_or(Id::USUAL.name());
    let services = &call.services;
    let provider = match Id::of(connector) {
        Some(id) => {
            let prepared = services.apps.providers.prepare(services, &call.db, id);
            prepared.await?.provider
        }
        None => None,
    };
    let attempt = Attempt {
        call,
        provider: provider.ok_or_else(|| not_set_up(connector))?,
        scope: Scope {
            owner: Owner::new(&call.actor, organization),
            connector: connector.to_owned(),
            app: asked.app.to_owned(),
        },
        id: Uuid::new_v4().to_string(),
        since: Instant::now(),
        again,
    };
    let Attempt {
        provider, scope, ..
    } = &attempt;
    let row = match again {
        Some(row) => row.clone(),
        None => {
            let reserved = Box::pin(attempt.reserve(asked.name)).await;
            reserved.map_err(|error| {
                attempt.log(None, "initial_save_failed");
                match organization {
                    Some(_) => name_taken(error),
                    None => error,
                }
            })?
        }
    };
    let back = services.site.page("/integrations/callback");
    let context = scope.owner.context(None);
    let mut begun = match provider.begin(&context, &scope.app, &back).await {
        Ok(begun) => begun,
        Err(failure) => {
            let outcome = match failure.is(NO_SIGN_IN) {
                true => "auth_config_unavailable",
                false => "provider_failed",
            };
            attempt.log(Some(&row.id), outcome);
            attempt.fail(&row).await;
            return Err(attempt.refused(&row, failure));
        }
    };
    let is_hosted = attempt.is_hosted();
    let leftover = match is_hosted {
        true => None,
        false => Leftover::of(provider, scope, &begun.state),
    };
    let replaced = again.and_then(|again| again.account.as_deref());
    let replaced = replaced.filter(|account| {
        !account.is_empty() && *account != begun.state && (!is_hosted || *account != scope.app)
    });
    let replaced = replaced.and_then(|account| {
        let is_app = !is_hosted && begun.state == scope.app;
        let account = if is_app { &begun.state } else { account };
        Leftover::of(provider, scope, account)
    });
    if let Some(address) = begun
        .address
        .as_deref()
        .filter(|address| !address.is_empty())
    {
        // An app opens this address, so that nothing but a web page may get there.
        let url = Url::parse(trim(address)).ok();
        let url = url.filter(|url| matches!(url.scheme(), "http" | "https"));
        let Some(url) = url else {
            attempt.log(Some(&row.id), "invalid_authorization_url");
            attempt.fail(&row).await;
            if let Some(leftover) = &leftover {
                leftover.remove(call, provider, false).await;
            }
            let message = "The app returned an invalid sign-in URL.";
            return Err(ClientError::new(Kind::ServiceUnavailable, message).into());
        };
        begun.address = Some(url.into());
    }
    let left = (replaced.as_ref(), leftover.as_ref());
    let is_saved = match Box::pin(attempt.save(&row, &begun, left)).await {
        Ok(is_saved) => is_saved,
        Err(error) => {
            // The row fails first, or the removal would wait for it as for a sign-in under way.
            attempt.log(Some(&row.id), "save_failed");
            attempt.fail(&row).await;
            if let Some(leftover) = &leftover {
                leftover.remove(call, provider, false).await;
            }
            return Err(error);
        }
    };
    if !is_saved {
        attempt.log(Some(&row.id), "superseded");
        if let Some(leftover) = &leftover {
            leftover.remove(call, provider, true).await;
        }
        return Err(match again {
            Some(_) => {
                let message = "This connection changed. Try again.";
                ClientError::new(Kind::Conflict, message).into()
            }
            None => Error::Missing,
        });
    }
    if let Some(replaced) = &replaced {
        replaced.remove(call, provider, true).await;
    }
    let is_pending = begun.is_pending();
    let outcome = match is_pending {
        true => "authorization_ready",
        false => "connected",
    };
    attempt.log(Some(&row.id), outcome);
    if !is_pending {
        connected(call, "connections.begin", &row.id).await;
    }
    announce(call, organization);
    let begun: Object = [
        ("connectionId", Value::from(row.id)),
        ("authorizationUrl", begun.address.into()),
    ]
    .into_iter()
    .collect();
    Ok(begun.into())
}
