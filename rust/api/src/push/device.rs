//! The devices an account's notifications go to. Mirrors the writing half of
//! `packages/adapters/src/notifications/push-token-store.ts`.

use std::sync::Arc;

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, parse_json, trim};
use rakazo_core::sealed::{Sealer, digest};
use rakazo_db::query::{Options, Queries, Transaction, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};
use rakazo_db::{Database, Row};
use serde_json::{Map, Value};

use crate::rpc::error::Error;

/// The sign-in a device registers with. Its registration goes when the sign-in does.
pub struct Device<'a> {
    pub user_id: &'a str,
    pub session_id: &'a str,
}

/// Each token's lock is taken in the order of these names, and rows only after them all, so two
/// devices registering at once never wait for each other.
pub(super) async fn lock(tx: &Transaction, kind: &str, key: &str) -> Result<(), Error> {
    let sql = "SELECT pg_advisory_xact_lock(hashtextextended($1::text, 0))::text";
    tx.rows(sql, &[&format!("{kind}:{key}")]).await?;
    Ok(())
}

impl Device<'_> {
    /// Keeps the sign-in from ending until the transaction does, so that a registration that lost
    /// a race with signing out publishes no token.
    async fn hold(&self, tx: &Transaction) -> Result<(), Error> {
        let sql = r#"SELECT 1 FROM "session" WHERE "id" = $1 AND "userId" = $2
            AND "expiresAt" > CURRENT_TIMESTAMP FOR UPDATE"#;
        let found: Option<Row> = tx.first(sql, &[&self.session_id, &self.user_id]).await?;
        match found {
            Some(_) => Ok(()),
            None => Err(ClientError::new(Kind::Unauthorized, "Unauthorized").into()),
        }
    }

    /// Sends the account's notifications to this device from now on.
    pub async fn save(
        &self,
        db: &Database,
        sealer: &Arc<Sealer>,
        token: &str,
        presentation: Option<&str>,
    ) -> Result<(), Error> {
        let Self {
            user_id,
            session_id,
        } = self;
        let token = trim(token);
        let known = digest(token);
        let sealed = sealer.seal(token, &format!("push-token:{user_id}")).await?;
        let db = db.system("register or import a notification device");
        retry_conflicts(|| async {
            let tx = db.begin(Options::default()).await?;
            lock(&tx, "push-token", &known).await?;
            lock(&tx, "push-user", user_id).await?;
            self.hold(&tx).await?;
            // A device's token belongs to one account, and a sign-in is one device, so a new
            // token replaces the one before it.
            let sql = r#"DELETE FROM "push_registrations" WHERE ("tokenDigest" = $1 AND "userId" <> $2)
                OR ("userId" = $2 AND "sessionId" = $3 AND "tokenDigest" <> $1)"#;
            tx.execute(sql, &[&known, user_id, session_id]).await?;
            let sql = r#"INSERT INTO "push_registrations"
                    ("tokenDigest", "userId", "sessionId", "ciphertext", "presentation", "updatedAt")
                VALUES ($1, $2, $3, $4, $5, $6)
                ON CONFLICT ("userId", "tokenDigest") DO UPDATE SET "sessionId" = EXCLUDED."sessionId",
                    "ciphertext" = EXCLUDED."ciphertext", "presentation" = EXCLUDED."presentation",
                    "updatedAt" = EXCLUDED."updatedAt""#;
            let now = Timestamp::now();
            let params: [&dyn Param; 6] =
                [&known, user_id, session_id, &sealed, &presentation, &now];
            tx.execute(sql, &params).await?;
            tx.commit().await?;
            Ok::<_, Error>(())
        })
        .await
    }

    /// Lets calls ring on this device. What it registered before and does not name now stays.
    pub async fn save_for_calls(
        &self,
        db: &Database,
        sealer: &Arc<Sealer>,
        registration: &Map<String, Value>,
    ) -> Result<(), Error> {
        let Self {
            user_id,
            session_id,
        } = self;
        let given = |name: &str| registration.get(name).and_then(Value::as_str);
        let id = digest(given("deviceId").unwrap_or_default());
        let record = format!("call-push:{id}");
        let db = db.system("register a call notification device");
        retry_conflicts(|| async {
            let tx = db.begin(Options::default()).await?;
            lock(&tx, "push-device", &id).await?;
            if let Some(token) = given("expoToken") {
                lock(&tx, "push-expo", &digest(token)).await?;
            }
            lock(&tx, "push-user", user_id).await?;
            if let Some(token) = given("voipToken") {
                lock(&tx, "push-voip", &digest(token)).await?;
            }
            self.hold(&tx).await?;
            let sql = r#"SELECT "ciphertext" FROM "call_push_devices" WHERE "id" = $1 AND "userId" = $2"#;
            let mut merged = match tx.first(sql, &[&id, user_id]).await? {
                Some(row) => {
                    let before = sealer.open(row.try_get(0)?, &record).await?;
                    parse_json(&before).map_err(Failure::from)?
                }
                None => Map::new(),
            };
            for (name, value) in registration {
                merged.insert(name.clone(), value.clone());
            }
            if given("voipToken").is_some() && given("voipAppId").is_none() {
                merged.shift_remove("voipAppId");
            }
            let sealed = sealer.seal(&json_text(&merged), &record).await?;
            let known = |name: &str| merged.get(name).and_then(Value::as_str).map(digest);
            let (expo, voip) = (known("expoToken"), known("voipToken"));
            // A token has one owner, even after the app was installed again or handed over.
            let sql = r#"DELETE FROM "call_push_devices" WHERE "id" <> $1
                AND ("expoTokenDigest" = $2 OR "voipTokenDigest" = $3)"#;
            tx.execute(sql, &[&id, &expo, &voip]).await?;
            let sql = r#"INSERT INTO "call_push_devices"
                    ("id", "userId", "sessionId", "ciphertext", "expoTokenDigest", "voipTokenDigest", "updatedAt")
                VALUES ($1, $2, $3, $4, $5, $6, $7)
                ON CONFLICT ("id") DO UPDATE SET "userId" = EXCLUDED."userId",
                    "sessionId" = EXCLUDED."sessionId", "ciphertext" = EXCLUDED."ciphertext",
                    "expoTokenDigest" = EXCLUDED."expoTokenDigest",
                    "voipTokenDigest" = EXCLUDED."voipTokenDigest", "updatedAt" = EXCLUDED."updatedAt""#;
            let now = Timestamp::now();
            let params: [&dyn Param; 7] =
                [&id, user_id, session_id, &sealed, &expo, &voip, &now];
            tx.execute(sql, &params).await?;
            tx.commit().await?;
            Ok::<_, Error>(())
        })
        .await
    }

    /// Stops every kind of notification to this device.
    pub async fn forget(&self, db: &Database) -> Result<(), Error> {
        let db = db.system("revoke or retarget a session's notification registration");
        retry_conflicts(|| async {
            let tx = db.begin(Options::default()).await?;
            lock(&tx, "push-user", self.user_id).await?;
            for table in [
                "call_push_devices",
                "desktop_push_devices",
                "push_registrations",
            ] {
                let sql =
                    format!(r#"DELETE FROM "{table}" WHERE "userId" = $1 AND "sessionId" = $2"#);
                tx.execute(&sql, &[&self.user_id, &self.session_id]).await?;
            }
            tx.commit().await?;
            Ok::<_, Error>(())
        })
        .await
    }
}
