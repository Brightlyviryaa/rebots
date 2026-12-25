//! Ends a member's connection to a provider. Mirrors `modelDisconnectPreview` in
//! `apps/api/src/bots/model-pins.ts`, `models.disconnect` in `apps/api/src/routes/models.ts` and
//! `cancelProvider` in `packages/adapters/src/runtime/pi/models/pi-oauth.ts`.

use std::time::Duration;

use rakazo_contract::value::{Object, Value};
use rakazo_db::query::{Isolation, Options, Queries, Scoped, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};

use super::catalog::stored;
use super::owned;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// How many names of what a connection runs are shown.
const NAMES_MAX: i64 = 3;
/// How often to look whether another process is done saving a sign-in.
const SAVING: Duration = Duration::from_millis(250);
/// The apps a sign-in can begin in.
const SURFACES: [&str; 4] = ["web", "desktop", "ios", "android"];

/// The choices of the member `$1` that run on the connections `$3` of the providers `$2`. Choices
/// from before they named a connection ran on the provider's last one.
const CHOICES: &str = r#""userId" = $1 AND "provider" = ANY($2)
    AND ("credentialId" = ANY($3) OR ($4 AND "credentialId" IS NULL AND "creditOfferingId" IS NULL))"#;

/// The names of up to `$3` rows and how many there are, for models of the providers `$2` that the
/// member `$1` picked in their Spaces.
fn uses(table: &str, active: &str) -> String {
    let own = format!(
        r#"FROM "{table}" AS item WHERE item."userId" = $1 AND item."modelProvider" = ANY($2) AND {active}
            AND EXISTS (SELECT 1 FROM "space_members"
                WHERE "space_members"."spaceId" = item."spaceId" AND "space_members"."userId" = $1)"#
    );
    format!(
        r#"SELECT ARRAY(SELECT item."name" {own} ORDER BY item."name" LIMIT $3), (SELECT count(*) {own})"#
    )
}

/// What stops working when the connection ends.
pub async fn preview(call: &Call, provider: &str, id: &str) -> Result<Value, Error> {
    let user_id = &call.actor.user_id;
    let names = owned(&stored(provider));
    let sql =
        r#"SELECT "id" FROM "user_model_credentials" WHERE "userId" = $1 AND "provider" = ANY($2)"#;
    let connections = call.db.rows(sql, &[user_id, &names]).await?;
    let connections: Vec<&str> = connections
        .iter()
        .map(|row| row.try_get(0))
        .collect::<Result<_, _>>()?;
    let mut main = false;
    let mut other = false;
    let mut used_by: Vec<String> = Vec::new();
    let mut total = 0;
    if connections.contains(&id) {
        let last = connections.len() == 1;
        let reason = "what disconnecting a model connection takes with it";
        let system = call.services.db.system(reason);
        let sql = format!(
            r#"SELECT "role" = 'main' AND "position" = 0 FROM "user_model_role_choices" WHERE {CHOICES}
            UNION ALL SELECT "role" = 'main' AND "position" = 0 FROM "space_model_role_choices" WHERE {CHOICES}"#
        );
        let ids = vec![id.to_owned()];
        let params: [&dyn Param; 4] = [user_id, &names, &ids, &last];
        for row in system.rows(&sql, &params).await? {
            let runs_main: bool = row.try_get(0)?;
            main |= runs_main;
            other |= !runs_main;
        }
        let bots = uses("bots", r#"item."archivedAt" IS NULL"#);
        let routines = uses(
            "routines",
            r#"item."active" AND EXISTS (SELECT 1 FROM "bots"
                WHERE "bots"."id" = item."botId" AND "bots"."archivedAt" IS NULL)"#,
        );
        for sql in [bots, routines] {
            // Only those of the last connection have no other to run on.
            let shown = if last { NAMES_MAX } else { 0 };
            let params: [&dyn Param; 3] = [user_id, &names, &shown];
            if let Some(row) = system.first(&sql, &params).await? {
                used_by.extend(row.try_get::<_, Vec<String>>(0)?);
                total += row.try_get::<_, i64>(1)?;
            }
        }
        used_by.truncate(NAMES_MAX as usize);
    }
    let preview: Object = [
        ("mainModel", Value::from(main)),
        ("otherChoice", other.into()),
        ("usedBy", used_by.into()),
        ("usedByTotal", total.into()),
    ]
    .into_iter()
    .collect();
    Ok(preview.into())
}

/// The sign-ins of one member with one provider, or only those that would renew one connection.
struct SignIns<'a> {
    call: &'a Call,
    db: Scoped,
    provider: &'a str,
    /// How the scope of each ends; nothing stands for all.
    renews: Option<String>,
}

const SIGN_INS: &str = r#""userId" = $1 AND "provider" = $2 AND ($3::text IS NULL OR right("scope", length($3)) = $3)"#;

impl SignIns<'_> {
    fn params(&self) -> [&dyn Param; 3] {
        [&self.call.actor.user_id, &self.provider, &self.renews]
    }

    /// Ends them all, so that none stores a connection after it was removed. The delete decides
    /// which process says that a sign-in ended.
    async fn end(&self) -> Result<(), Error> {
        let sql = format!(
            r#"SELECT "id" FROM "model_oauth_sessions" WHERE {SIGN_INS} AND "status" = 'pending'"#
        );
        for row in self.db.rows(&sql, &self.params()).await? {
            let id: String = row.try_get(0)?;
            self.end_waiting(&id).await?;
        }
        let sql = format!(
            r#"DELETE FROM "model_oauth_sessions" WHERE {SIGN_INS} AND "status" <> 'saving'"#
        );
        self.db.execute(&sql, &self.params()).await?;
        // One that is being saved lands first. Its process renews the lease until it is done or
        // stops.
        let sql = format!(
            r#"SELECT 1 FROM "model_oauth_sessions" WHERE {SIGN_INS} AND "status" = 'saving' AND "leaseExpiresAt" > $4"#
        );
        loop {
            let now = Timestamp::now();
            let [user, provider, renews] = self.params();
            let saving = self.db.first(&sql, &[user, provider, renews, &now]).await?;
            if saving.is_none() {
                return Ok(());
            }
            tokio::time::sleep(SAVING).await;
        }
    }

    /// Ends one that still waits for the person.
    async fn end_waiting(&self, id: &str) -> Result<(), Error> {
        let sql = r#"DELETE FROM "model_oauth_sessions" WHERE "id" = $1 AND "status" = 'pending'
            RETURNING "ciphertext" IS NOT NULL AND "ciphertext" <> '', "surface", "connectNumber",
                "leftAt" IS NOT NULL, "createdAt""#;
        let Some(row) = self.db.first(sql, &[&id]).await? else {
            return Ok(());
        };
        let hands_back: bool = row.try_get(0)?;
        let surface: Option<&str> = row.try_get(1)?;
        let attempt: Option<i32> = row.try_get(2)?;
        let left: bool = row.try_get(3)?;
        let started: Timestamp = row.try_get(4)?;
        let flow = if hands_back {
            "auth-url"
        } else {
            "device-code"
        };
        let mut fields = vec![
            ("model.sign_in.id", id.into()),
            ("model.sign_in.stage", "ended".into()),
            ("model.sign_in.provider", self.provider.into()),
            ("model.sign_in.flow", flow.into()),
            (
                "model.sign_in.elapsed_ms",
                (Timestamp::now().0 - started.0).max(0).into(),
            ),
        ];
        if let Some(attempt) = attempt {
            let surface = surface.filter(|surface| SURFACES.contains(surface));
            fields.extend(surface.map(|surface| ("model.sign_in.surface", surface.into())));
            fields.push(("model.sign_in.attempt", attempt.into()));
        }
        let reason = if left { "left" } else { "cancelled" };
        fields.push(("model.sign_in.reason", reason.into()));
        let log = &self.call.services.log;
        log.info("model sign-in lifecycle", &fields);
        Ok(())
    }
}

/// Removes one connection of a provider, or all of them where none is named, with the choices that
/// run on them in the account and in every Space.
pub async fn disconnect(call: &Call, provider: &str, id: Option<&str>) -> Result<(), Error> {
    let services = &call.services;
    let renews = id.map(|id| {
        let id = rakazo_core::js::json_text(&id);
        format!(",{id}]")
    });
    let reason = "retire a disconnected provider's sign-ins in every Space";
    let sign_ins = SignIns {
        call,
        db: services.db.system(reason),
        provider,
        renews,
    };
    sign_ins.end().await?;
    let options = Options {
        isolation: Isolation::Serializable,
        ..Options::default()
    };
    retry_conflicts(|| remove(call, provider, id, options)).await?;
    let topic = format!("preferences:{}", call.actor.user_id);
    services.signals.space_changed(&topic, "preferences");
    Ok(())
}

async fn remove(
    call: &Call,
    provider: &str,
    id: Option<&str>,
    options: Options,
) -> Result<(), Error> {
    let user_id = &call.actor.user_id;
    let names = owned(&stored(provider));
    let tx = call.db.begin(options).await?;
    let sql = r#"SELECT "id", "secretId" FROM "user_model_credentials"
        WHERE "userId" = $1 AND "provider" = ANY($2)"#;
    let rows = tx.rows(sql, &[user_id, &names]).await?;
    let mut ids: Vec<String> = Vec::new();
    let mut secrets: Vec<String> = Vec::new();
    for row in &rows {
        let connection: String = row.try_get(0)?;
        if id.is_none_or(|id| id == connection) {
            ids.push(connection);
            secrets.push(row.try_get(1)?);
        }
    }
    if id.is_some() && ids.is_empty() {
        return Ok(());
    }
    let last = ids.len() == rows.len();
    let params: [&dyn Param; 4] = [user_id, &names, &ids, &last];
    let sql = format!(r#"DELETE FROM "user_model_role_choices" WHERE {CHOICES}"#);
    tx.execute(&sql, &params).await?;
    let everywhere = tx
        .elevate("disconnect a model connection from every Space")
        .await?;
    let sql = format!(r#"DELETE FROM "space_model_role_choices" WHERE {CHOICES}"#);
    everywhere.execute(&sql, &params).await?;
    everywhere.restore().await?;
    if !ids.is_empty() {
        let sql = r#"DELETE FROM "user_model_credentials" WHERE "userId" = $1 AND "id" = ANY($2)"#;
        tx.execute(sql, &[user_id, &ids]).await?;
        // What another connection or a voice still uses is kept.
        let sql = r#"DELETE FROM "secrets" WHERE "id" = ANY($1)
            AND NOT EXISTS (SELECT 1 FROM "user_model_credentials" WHERE "secretId" = "secrets"."id")
            AND NOT EXISTS (SELECT 1 FROM "user_voice_credentials" WHERE "secretId" = "secrets"."id")"#;
        tx.execute(sql, &[&secrets]).await?;
    }
    tx.commit().await?;
    Ok(())
}
