//! The sign-ins that an organization's admins share with chosen bots. Mirrors
//! `apps/api/src/routes/organization-vault.ts`. Signing in happens in a protected browser: where
//! one is set up, the TypeScript API does it.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Name, Param};

use crate::organizations::{admin_required, lock_managed, managed};
use crate::routes::{given, ok};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 7] = procedures![
    "organizations/vault/settings" => settings,
    "organizations/vault/signIn" => sign_in,
    "organizations/vault/revokeSession" => revoke_session,
    "organizations/vault/list" => list,
    "organizations/vault/create" => create,
    "organizations/vault/setAgents" => set_agents,
    "organizations/vault/remove" => remove,
];

fn missing() -> Error {
    ClientError::new(Kind::NotFound, "Organization login not found").into()
}

/// An admin's work on the vault of the Space's organization.
struct Managing {
    tx: Transaction,
    organization: String,
}

impl Managing {
    async fn begin(call: &Call, changes: bool) -> Result<Self, Error> {
        let services = &call.services;
        let db = services
            .db
            .system("manage the vault of the active organization");
        let tx = db.begin(Options::default()).await?;
        let organization = if changes {
            lock_managed(&tx, &call.actor).await?
        } else {
            managed(&tx, &call.actor).await?
        };
        let organization = organization.ok_or_else(admin_required)?;
        Ok(Self { tx, organization })
    }

    async fn end(self, call: &Call) -> Result<(), Error> {
        self.tx.commit().await?;
        call.services
            .signals
            .organization_changed(&self.organization);
        Ok(())
    }

    async fn logins(&self, id: Option<&str>) -> Result<Vec<Value>, Error> {
        let sql = r#"SELECT login."id", login."name", login."origin", login."sessionCipher" IS NOT NULL,
                ARRAY(SELECT given."botId" FROM "organization_login_grants" AS given
                    JOIN "bots" AS bot ON bot."id" = given."botId"
                    WHERE given."loginId" = login."id" AND bot."archivedAt" IS NULL
                    ORDER BY given."botId")
            FROM "organization_logins" AS login
            WHERE login."organizationId" = $1 AND ($2::text IS NULL OR login."id" = $2)
            ORDER BY login."name", login."id""#;
        let mut logins = Vec::new();
        for row in self.tx.rows(sql, &[&self.organization, &id]).await? {
            let bots: Vec<String> = row.try_get(4)?;
            let login = Object::from_iter([
                ("id", Value::from(row.try_get::<_, String>(0)?)),
                ("name", row.try_get::<_, String>(1)?.into()),
                ("origin", row.try_get::<_, String>(2)?.into()),
                ("hasSession", row.try_get::<_, bool>(3)?.into()),
                ("botIds", bots.into()),
            ]);
            logins.push(login.into());
        }
        Ok(logins)
    }

    async fn login(&self, id: &str) -> Result<Value, Error> {
        self.logins(Some(id)).await?.pop().ok_or_else(missing)
    }

    /// The bots among those chosen that work in the organization. Others are refused, unless they
    /// are `allowed` already.
    async fn active(&self, chosen: &[String], allowed: &[String]) -> Result<Vec<String>, Error> {
        if chosen.is_empty() {
            return Ok(Vec::new());
        }
        let sql = r#"SELECT bot."id" FROM "bots" AS bot JOIN "spaces" AS space ON space."id" = bot."spaceId"
            WHERE bot."id" = ANY($1) AND bot."archivedAt" IS NULL AND space."organizationId" = $2
            ORDER BY bot."id" FOR SHARE OF bot"#;
        let rows = self.tx.rows(sql, &[&chosen, &self.organization]).await?;
        let active = rows.iter().map(|row| row.try_get(0));
        let active: Vec<String> = active.collect::<Result<_, _>>()?;
        let is_known = |id| active.contains(id) || allowed.contains(id);
        if chosen.iter().all(is_known) {
            return Ok(active);
        }
        let message = "Choose active agents in this organization";
        Err(ClientError::new(Kind::BadRequest, message).into())
    }

    async fn allow(&self, login: &str, bots: &[String]) -> Result<(), Error> {
        let sql = r#"INSERT INTO "organization_login_grants" ("loginId", "botId")
            SELECT $1, bot FROM unnest($2::text[]) AS bot ON CONFLICT DO NOTHING"#;
        self.tx.execute(sql, &[&login, &bots]).await?;
        Ok(())
    }
}

fn ids(input: &Value, name: &str) -> Vec<String> {
    let ids = input.at(name).as_array().unwrap_or_default().iter();
    ids.filter_map(Value::as_str).map(str::to_owned).collect()
}

async fn settings(call: Call, _: Value) -> Result<Value, Error> {
    let managing = Managing::begin(&call, false).await?;
    let logins = managing.logins(None).await?;
    let sql = r#"SELECT bot."id", bot."name" FROM "bots" AS bot JOIN "spaces" AS space ON space."id" = bot."spaceId"
        WHERE bot."archivedAt" IS NULL AND space."organizationId" = $1 ORDER BY bot."name", bot."id""#;
    let mut agents: Vec<Value> = Vec::new();
    for row in managing.tx.rows(sql, &[&managing.organization]).await? {
        let agent = Object::from_iter([
            ("id", Value::from(row.try_get::<_, String>(0)?)),
            ("name", row.try_get::<_, String>(1)?.into()),
        ]);
        agents.push(agent.into());
    }
    managing.tx.commit().await?;
    let settings = Object::from_iter([
        (
            "signInAvailable",
            Value::from(call.services.site.protected_browser),
        ),
        ("logins", logins.into()),
        ("agents", agents.into()),
    ]);
    Ok(settings.into())
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    let managing = Managing::begin(&call, false).await?;
    let logins = managing.logins(None).await?;
    managing.tx.commit().await?;
    Ok(logins.into())
}

/// Where no protected browser is set up, which is everywhere that this is asked.
async fn sign_in(call: Call, input: Value) -> Result<Value, Error> {
    let managing = Managing::begin(&call, false).await?;
    managing.login(given(&input, "loginId")).await?;
    managing.tx.commit().await?;
    let message = "Protected sign-in is unavailable";
    Err(ClientError::new(Kind::BadRequest, message).into())
}

async fn revoke_session(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "loginId");
    let managing = Managing::begin(&call, true).await?;
    let sql = r#"UPDATE "organization_logins" SET "sessionCipher" = NULL, "sessionVersion" = "sessionVersion" + 1
        WHERE "id" = $1 AND "organizationId" = $2"#;
    managing
        .tx
        .execute(sql, &[&id, &managing.organization])
        .await?;
    let login = managing.login(id).await?;
    managing.end(&call).await?;
    Ok(login)
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    let managing = Managing::begin(&call, true).await?;
    let bots = managing.active(&ids(&input, "botIds"), &[]).await?;
    let id = row_id::create()?;
    let sql = r#"INSERT INTO "organization_logins" ("id", "organizationId", "name", "origin") VALUES ($1, $2, $3, $4)"#;
    let (name, origin) = (Name(given(&input, "name")), given(&input, "origin"));
    let params: [&dyn Param; 4] = [&id, &managing.organization, &name, &origin];
    managing.tx.execute(sql, &params).await?;
    managing.allow(&id, &bots).await?;
    let login = managing.login(&id).await?;
    managing.end(&call).await?;
    Ok(login)
}

async fn set_agents(call: Call, input: Value) -> Result<Value, Error> {
    let id = given(&input, "loginId");
    let managing = Managing::begin(&call, true).await?;
    let sql = r#"SELECT 1 FROM "organization_logins" WHERE "id" = $1 AND "organizationId" = $2 FOR UPDATE"#;
    let params: [&dyn Param; 2] = [&id, &managing.organization];
    let found = managing.tx.first(sql, &params).await?;
    found.ok_or_else(missing)?;
    if input.at("expectedBotIds").is_truthy() {
        let sorted = |mut ids: Vec<String>| {
            ids.sort_unstable();
            ids.dedup();
            ids
        };
        let current = ids(&managing.login(id).await?, "botIds");
        if sorted(current) != sorted(ids(&input, "expectedBotIds")) {
            let message = "Agent access changed. Reopen Manage access and try again.";
            return Err(ClientError::new(Kind::Conflict, message).into());
        }
    }
    let sql = r#"SELECT "botId" FROM "organization_login_grants" WHERE "loginId" = $1"#;
    let rows = managing.tx.rows(sql, &[&id]).await?;
    let allowed = rows.iter().map(|row| row.try_get(0));
    let allowed: Vec<String> = allowed.collect::<Result<_, _>>()?;
    let bots = managing.active(&ids(&input, "botIds"), &allowed).await?;
    let sql = r#"DELETE FROM "organization_login_grants" WHERE "loginId" = $1 AND NOT ("botId" = ANY($2))"#;
    managing.tx.execute(sql, &[&id, &bots]).await?;
    managing.allow(id, &bots).await?;
    let login = managing.login(id).await?;
    managing.end(&call).await?;
    Ok(login)
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    let managing = Managing::begin(&call, true).await?;
    let sql = r#"DELETE FROM "organization_logins" WHERE "id" = $1 AND "organizationId" = $2"#;
    let id = given(&input, "loginId");
    let params: [&dyn Param; 2] = [&id, &managing.organization];
    if managing.tx.execute(sql, &params).await? == 0 {
        return Err(missing());
    }
    managing.end(&call).await?;
    Ok(ok())
}
