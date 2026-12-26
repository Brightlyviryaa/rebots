//! Finds out whether a sign-in that was begun is finished, and which account it made. Clients ask
//! this again and again, so that whatever is not sure yet answers the connection as it is. Mirrors
//! `apps/api/src/integrations/connection-complete.ts` and `connection-identity.ts` beside it.

use std::time::Duration;

use futures_util::{StreamExt, TryStreamExt, stream};
use rakazo_connectors::{Context, Provider};
use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_core::logging::Level;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::begin::{Asked, begin};
use super::cleanup::{Leftover, Outcome};
use super::health::Check;
use super::hosted::{self, unfinished};
use super::owner::{ACTIVE, Held, Owner, Scope};
use super::providers::{Id, Prepared};
use super::{
    COLUMNS, Saved, announce, connected, credentials_changed, managed_one, not_set_up,
    require_organization, without_provider,
};
use crate::integrations::permits;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::policy::tool_key;

/// How long one waits for its turn before it answers the connection as it is.
const WAIT: Duration = Duration::from_secs(2);
/// How many accounts are asked at once whose mailbox they are.
const AT_ONCE: usize = 4;

/// What became of a connection.
enum Ended {
    Same,
    Connected,
    /// It was given up. Another one with the same account may be shown in its place.
    GivenUp,
    /// The Space does not allow the app any more.
    Refused,
}

/// An account that another connection has already.
enum Twin {
    None,
    Unsure,
    Found(Box<Saved>),
}

struct Completion<'a> {
    call: &'a Call,
    scope: Scope,
    prepared: &'a Prepared,
    provider: &'a Provider,
    context: Context,
}

/// Whether there is still something to find out. Looking at the catalog connects a row without
/// its account, which the next question stores.
fn is_settling(row: &Saved) -> bool {
    let has_no_account = row.organization.is_none() && row.account.as_ref() == Some(&row.app);
    row.status != "connected" || has_no_account
}

impl Completion<'_> {
    fn warn(&self, message: &str, row: &Saved, failure: &Failure) {
        let fields = [
            ("connectionId", row.id.as_str().into()),
            ("connectorId", self.scope.connector.as_str().into()),
            ("provider", self.scope.app.as_str().into()),
        ];
        let log = &self.call.services.log;
        log.emit(Level::Warn, message, Some(failure), &fields);
    }

    fn is_shared(&self) -> bool {
        self.scope.owner.organization.is_some()
    }

    async fn find(&self, tx: &Transaction, id: &str) -> Result<Saved, Error> {
        let owns = self.scope.owner.owns();
        let sql = format!(
            r#"SELECT {COLUMNS} FROM "connections" AS item WHERE {owns} AND item."id" = $3"#
        );
        let (place, person) = self.scope.owner.params();
        let row = tx.first(&sql, &[&place, &person, &id]).await?;
        Saved::read(&row.ok_or(Error::Missing)?)
    }

    /// Ends the row, keeping the account by which it can be ended at the provider.
    async fn give_up(
        &self,
        tx: &Transaction,
        row: &Saved,
        account: Option<&str>,
    ) -> Result<(), Error> {
        let sql = r#"UPDATE "connections" SET "status" = 'revoked',
            "providerRef" = COALESCE($2, "providerRef"), "updatedAt" = $3 WHERE "id" = $1"#;
        let params: [&dyn Param; 3] = [&row.id, &account, &Timestamp::now()];
        tx.execute(sql, &params).await?;
        Ok(())
    }

    fn leftover(&self, account: Option<&str>) -> Leftover {
        Leftover {
            scope: self.scope.clone(),
            account: account.map(str::to_owned),
        }
    }

    /// The page of a connection that was revoked can still be finished, so what it left is ended
    /// here. The row stays as it is, which tells the caller to stop asking. A failure leaves the
    /// job to do it, which does not go with a transaction that may have failed itself.
    async fn clear(&self, held: Held, row: Saved) -> Result<(Ended, Saved), Error> {
        let account = row.account.as_deref().map(trim);
        let account = account.filter(|account| !account.is_empty() && *account != row.app);
        let leftover = self.leftover(account);
        let tx = &held.tx;
        let cleared = async {
            let outcome = leftover.end(tx, self.provider, None).await?;
            // One that is signing in may have any of the accounts. Nobody asks about this row
            // again, so that a job looks once that one has its own.
            if let (Outcome::Undecided, Some(next)) = (outcome, outcome.next()) {
                leftover.record(tx, next).await?;
            }
            Ok::<_, Error>(())
        };
        match cleared.await {
            Ok(()) => held.commit().await?,
            Err(error) => {
                drop(held);
                let recorded = leftover.record_alone(&self.call.db, Timestamp::now()).await;
                let Err(unrecorded) = recorded else {
                    let message = "connections.complete remote cleanup failed for revoked row";
                    self.warn(message, &row, &error.into_failure());
                    return Ok((Ended::Same, row));
                };
                let mut fields = vec![
                    ("connectionId", row.id.as_str().into()),
                    ("connectorId", row.connector.as_str().into()),
                    ("provider", row.app.as_str().into()),
                ];
                fields.extend(account.map(|account| ("providerRef", account.into())));
                let message = "connections.complete could not record its cleanup; remove the authorization at the provider by hand";
                let unrecorded = unrecorded.into_failure();
                self.call.services.log.error(message, &unrecorded, &fields);
                return Err(unrecorded.into());
            }
        }
        Ok((Ended::Same, row))
    }

    /// Which account the sign-in made. Nothing where it is not sure yet, and an empty one where
    /// there is none to know.
    async fn account(
        &self,
        tx: &Transaction,
        row: &Saved,
    ) -> Result<Option<Option<String>>, Error> {
        let Self {
            call,
            scope,
            provider,
            context,
            ..
        } = self;
        // A sign-in with a name of its own says which account it made. Any other one can only be
        // told by what the others are.
        let is_named = row.own_account().is_some();
        if self.is_shared() && !is_named && provider.cancels() {
            return Ok(None);
        }
        let siblings = match is_named {
            true => Vec::new(),
            false => {
                let others = format!(r#"item."id" <> $5 AND item."status" IN {ACTIVE}"#);
                let rows = scope.rows(tx, COLUMNS, &others, &[&row.id]).await?;
                rows.iter()
                    .map(Saved::read)
                    .collect::<Result<Vec<_>, _>>()?
            }
        };
        let is_hosted = self.is_shared() && !is_named && provider.is_hosted();
        let before = match is_hosted {
            true => hosted::read(&call.services, row).and_then(|sign_in| sign_in.before),
            false => None,
        };
        if is_hosted && before.is_none() {
            return Ok(None);
        }
        let mut others = before.clone().unwrap_or_default();
        let found = async {
            for sibling in &siblings {
                let account = sibling.account.as_deref().map(trim);
                let account = account.filter(|account| !account.is_empty());
                let Some(account) = account.filter(|account| *account != sibling.app) else {
                    // The new account may as well be the one of this sibling. A connected row has
                    // no claim on it at all.
                    if sibling.status == "pending" {
                        return Ok(None);
                    }
                    continue;
                };
                let is_open = sibling.status == "pending" && provider.cancels();
                let is_known = before
                    .as_ref()
                    .is_some_and(|before| before.iter().any(|known| known == account));
                if is_open || is_known {
                    continue;
                }
                let other = provider.account(context, &scope.app, Some(account), &[]);
                let Some(other) = other.await? else {
                    return Ok(None);
                };
                others.push(other);
            }
            let current = row.account.as_deref();
            let found = provider.account(context, &scope.app, current, &others);
            Ok::<_, Failure>(Some(found.await?))
        };
        let found = match found.await {
            Ok(Some(found)) => found,
            Ok(None) => return Ok(None),
            // Not being able to ask does not mean that there is none: the next question asks again.
            Err(failure) => {
                let message = "connections.complete could not resolve the connected account";
                self.warn(message, row, &failure);
                return Ok(None);
            }
        };
        if found.is_none() {
            if before.is_some() {
                let message = "Shared sign-in has no uniquely identifiable new account";
                let fields = [("connectionId", row.id.as_str().into())];
                call.services.log.debug(message, &fields);
            }
            // One more account needs its own name, by which its tools are used and it is ended.
            let is_further = row.status != "connected" && !siblings.is_empty();
            if self.is_shared() || is_named || is_further {
                return Ok(None);
            }
        }
        Ok(Some(found))
    }

    /// Whether another connection has the same mailbox under another account.
    async fn twin(&self, tx: &Transaction, row: &Saved, account: &str) -> Result<Twin, Error> {
        let condition = r#"item."status" = 'connected' AND item."id" <> $5"#;
        let scope = &self.scope;
        // Someone's app is the same however an older connection wrote it.
        let sql = format!(
            r#"SELECT {COLUMNS} FROM "connections" AS item WHERE {} AND item."connectorId" = $3
                AND lower(item."provider") = lower($4) AND {condition}"#,
            scope.owner.owns()
        );
        let (place, person) = scope.owner.params();
        let params: [&dyn Param; 5] = [&place, &person, &row.connector, &row.app, &row.id];
        let rows = tx.rows(&sql, &params).await?;
        let rows = rows
            .iter()
            .map(Saved::read)
            .collect::<Result<Vec<_>, _>>()?;
        let others = rows.into_iter().filter(|other| {
            let other = other.own_account();
            other.is_some_and(|other| other != account)
        });
        let others: Vec<Saved> = others.collect();
        let Self {
            provider, context, ..
        } = self;
        let identified = async {
            let identities = provider.identities(context, &row.app).await?;
            let own = provider.identity(context, &identities, account).await?;
            let Some(own) = own.filter(|own| !own.is_empty()) else {
                return Ok(None);
            };
            let mut asked = Vec::new();
            for (index, other) in others.iter().enumerate() {
                let (identities, account) = (&identities, other.own_account().unwrap_or_default());
                asked.push(async move {
                    let identity = provider.identity(context, identities, account).await?;
                    Ok::<_, Failure>((index, identity))
                });
            }
            let known = stream::iter(asked).buffered(AT_ONCE);
            let known: Vec<_> = known.try_collect().await?;
            let same = known
                .into_iter()
                .find(|(_, identity)| *identity == Some(own.clone()));
            Ok::<_, Failure>(same.map(|(index, _)| index))
        };
        match identified.await {
            Ok(index) => {
                let found = index.and_then(|index| others.into_iter().nth(index));
                Ok(found.map_or(Twin::None, |found| Twin::Found(found.into())))
            }
            Err(failure) => {
                let message = "connections.complete could not verify account identity";
                let fields = [("connectionId", row.id.as_str().into())];
                let log = &self.call.services.log;
                log.emit(Level::Warn, message, Some(&failure), &fields);
                Ok(Twin::Unsure)
            }
        }
    }

    /// The active connection that already has what this one would get.
    async fn taken(
        &self,
        tx: &Transaction,
        row: &Saved,
        account: &str,
        is_known: bool,
    ) -> Result<Option<Saved>, Error> {
        let status = match is_known {
            true => "('connected')",
            false => ACTIVE,
        };
        let condition = format!(
            r#"item."id" <> $5 AND item."providerRef" = $6 AND item."status" IN {status} LIMIT 1"#
        );
        let more: [&dyn Param; 2] = [&row.id, &account];
        let found = self.scope.rows(tx, COLUMNS, &condition, &more).await?;
        found.first().map(Saved::read).transpose()
    }

    /// Saves what the sign-in came to, in a transaction that holds the app's accounts: nobody may
    /// end the account meanwhile that is about to be saved.
    async fn settle(&self, tx: &Transaction, row: Saved) -> Result<(Ended, Saved), Error> {
        let Self {
            call,
            scope,
            provider,
            context,
            ..
        } = self;
        if self.is_shared() && provider.is_hosted() {
            let expired = hosted::expire(&call.services, tx, provider, scope, &row).await?;
            if let Some(expired) = expired {
                return Ok((Ended::GivenUp, expired));
            }
        }
        if !provider.is_ready(context, &row.app).await? {
            return Ok((Ended::Same, row));
        }
        let Some(found) = self.account(tx, &row).await? else {
            return Ok((Ended::Same, row));
        };
        let account = found.as_deref().or(row.account.as_deref());
        let account = account.filter(|account| !account.is_empty());
        if let Some(account) = account
            && let Some(taken) = self.taken(tx, &row, account, found.is_some()).await?
        {
            if found.is_none() {
                return Ok((Ended::Same, row));
            }
            self.give_up(tx, &row, found.as_deref()).await?;
            return Ok((Ended::GivenUp, taken));
        }
        if let Some(account) = &found {
            match self.twin(tx, &row, account).await? {
                Twin::None => {}
                Twin::Unsure => return Ok((Ended::Same, row)),
                Twin::Found(twin) => {
                    self.give_up(tx, &row, Some(account)).await?;
                    let leftover = self.leftover(Some(account));
                    leftover.record(tx, Timestamp::now()).await?;
                    return Ok((Ended::GivenUp, *twin));
                }
            }
        }
        let was_connected = row.status == "connected";
        // An organization's connection serves all its Spaces, whose bots each follow their own
        // policy, so that the Space it was finished in never ends it.
        if !was_connected && !self.is_shared() {
            let keys = [tool_key("app", &row.app)];
            match permits::allow(tx, &call.actor, &call.caller, &keys).await {
                Err(Error::Client(_)) => {
                    self.give_up(tx, &row, account).await?;
                    if account.is_some() {
                        self.leftover(account).record(tx, Timestamp::now()).await?;
                    }
                    return Ok((Ended::Refused, row));
                }
                allowed => allowed?,
            }
        }
        let sql = r#"UPDATE "connections" SET "status" = 'connected',
            "providerRef" = COALESCE($2, "providerRef"), "updatedAt" = $3
            WHERE "id" = $1 AND "status" = $4"#;
        let params: [&dyn Param; 4] = [&row.id, &account, &Timestamp::now(), &row.status];
        let is_changed = tx.execute(sql, &params).await? > 0;
        if !is_changed {
            // The catalog connected it meanwhile, and does not know the account.
            let sql = r#"UPDATE "connections" SET "providerRef" = $2, "updatedAt" = $3
                WHERE "id" = $1 AND "status" = 'connected' AND $2::text IS NOT NULL"#;
            let params: [&dyn Param; 3] = [&row.id, &account, &Timestamp::now()];
            tx.execute(sql, &params).await?;
        }
        let next = self.find(tx, &row.id).await?;
        let ended = match is_changed && !was_connected {
            true => Ended::Connected,
            false => Ended::Same,
        };
        Ok((ended, next))
    }

    async fn run(&self, existing: &Saved) -> Result<(Ended, Saved), Error> {
        let Self { call, scope, .. } = self;
        let same = || Ok((Ended::Same, existing.clone()));
        let held = match scope.begin(&call.services, &call.db, WAIT).await {
            Err(Error::Busy) => return same(),
            held => held?,
        };
        let tx = &held.tx;
        if !scope.try_lock(tx).await? {
            return same();
        }
        if let Some(organization) = scope.owner.organization.as_deref() {
            require_organization(tx, &call.actor, Some(organization)).await?;
        }
        let row = self.find(tx, &existing.id).await?;
        if !self.prepared.is_current(tx).await? {
            return Err(credentials_changed());
        }
        if !is_settling(&row) {
            return Ok((Ended::Same, row));
        }
        if row.status == "revoked" {
            let is_hosted = self.is_shared() && self.provider.is_hosted();
            if is_hosted && row.own_account().is_none() {
                return Ok((Ended::Same, row));
            }
            return self.clear(held, row).await;
        }
        let ended = Box::pin(self.settle(tx, row)).await?;
        held.commit().await?;
        Ok(ended)
    }
}

/// The connection as it is once everything known of its sign-in is saved.
async fn completed(call: &Call, id: &str) -> Result<Saved, Error> {
    let existing = managed_one(&call.db, &call.actor, id).await?;
    let existing = existing.ok_or(Error::Missing)?;
    let connector = Id::of(&existing.connector);
    let connector = connector.ok_or_else(|| not_set_up(&existing.connector))?;
    if !is_settling(&existing) {
        return Ok(existing);
    }
    let services = &call.services;
    let prepared = services
        .apps
        .providers
        .prepare(services, &call.db, connector);
    let prepared = prepared.await?;
    let provider = prepared.provider.as_ref();
    let organization = existing.organization.as_deref();
    let owner = Owner::new(&call.actor, organization);
    let completion = Completion {
        call,
        prepared: &prepared,
        provider: provider.ok_or_else(without_provider)?,
        context: owner.context(None),
        scope: Scope {
            owner,
            connector: existing.connector.clone(),
            app: existing.app.clone(),
        },
    };
    let (ended, row) = Box::pin(completion.run(&existing)).await?;
    if matches!(ended, Ended::Connected) {
        // Once, although it is asked again and again.
        connected(call, "connections.complete", &row.id).await;
    }
    if !matches!(ended, Ended::Same) {
        announce(call, organization);
    }
    match ended {
        Ended::Refused => Err(permits::not_allowed()),
        _ => Ok(row),
    }
}

pub async fn complete(call: &Call, id: &str) -> Result<Value, Error> {
    let row = completed(call, id).await?;
    Ok(row.shown(row.organization.as_deref()).into())
}

fn begun(id: &str) -> Result<Value, Error> {
    let begun = [
        ("connectionId", Value::from(id)),
        ("authorizationUrl", Value::Null),
    ];
    Ok(begun.into_iter().collect::<Object>().into())
}

/// Signs in anew to an app of the organization, if its account does not work any more.
pub async fn reconnect(call: &Call, id: &str) -> Result<Value, Error> {
    let row = managed_one(&call.db, &call.actor, id).await?;
    let row = row.filter(|row| row.status != "revoked");
    let row = row.ok_or(Error::Missing)?;
    let organization = row.organization.as_deref().ok_or(Error::Missing)?;
    if row.status == "pending" {
        if row.account.as_deref().is_none_or(str::is_empty) {
            return Err(unfinished());
        }
        let row = Box::pin(completed(call, id)).await?;
        match row.status.as_str() {
            "connected" => return begun(&row.id),
            "revoked" => return Err(Error::Missing),
            "pending" => return Err(unfinished()),
            _ => {}
        }
    }
    if row.status == "connected" {
        let connector = Id::of(&row.connector).ok_or_else(without_provider)?;
        let services = &call.services;
        let prepared = services
            .apps
            .providers
            .prepare(services, &call.db, connector);
        let prepared = prepared.await?;
        let context = Owner::new(&call.actor, Some(organization)).context(None);
        let check = Check::ask(prepared.provider.as_ref(), &context).await?;
        if !check.has_ended(&row) {
            return begun(id);
        }
    }
    let asked = Asked {
        connector: Some(&row.connector),
        app: &row.app,
        name: &row.name,
    };
    begin(call, asked, Some(organization), Some(&row)).await
}
