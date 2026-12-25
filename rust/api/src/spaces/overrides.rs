//! The settings a Space replaces with its own for a member. Mirrors
//! `packages/db/src/spaces/space-settings.ts`.

use rakazo_core::failure::Failure;
use rakazo_db::query::{Isolation, Options, Queries, Scoped, Transaction, retry_conflicts};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};

use crate::auth::session::Actor;
use crate::rpc::error::Error;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    Models,
    Voice,
    Confirmations,
    Credentials,
}

impl Setting {
    const ALL: [Self; 4] = [
        Self::Models,
        Self::Voice,
        Self::Confirmations,
        Self::Credentials,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Models => "models",
            Self::Voice => "voice",
            Self::Confirmations => "confirmations",
            Self::Credentials => "credentials",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|setting| setting.name() == name)
    }
}

/// Whose copy of a setting a call is about: one it names, or else the Space's own where it has one
/// and the account's where not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Holder {
    Account,
    Space,
}

impl Holder {
    pub fn name(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Space => "space",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        [Self::Account, Self::Space]
            .into_iter()
            .find(|holder| holder.name() == name)
    }

    pub async fn in_use(
        db: &impl Queries,
        actor: &Actor,
        setting: Setting,
        asked: Option<Self>,
    ) -> Result<Self, Error> {
        if let Some(asked) = asked {
            return Ok(asked);
        }
        let sql = r#"SELECT 1 FROM "space_setting_overrides" WHERE "spaceId" = $1 AND "userId" = $2 AND "setting" = $3"#;
        let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &setting.name()];
        let own = db.first(sql, &params).await?.is_some();
        Ok(if own { Self::Space } else { Self::Account })
    }
}

/// The settings the Space has its own copy of, always in the same order.
pub async fn saved(db: &impl Queries, actor: &Actor) -> Result<Vec<String>, Error> {
    let sql =
        r#"SELECT "setting" FROM "space_setting_overrides" WHERE "spaceId" = $1 AND "userId" = $2"#;
    let rows = db.rows(sql, &[&actor.space_id, &actor.user_id]).await?;
    let saved: Vec<&str> = rows
        .iter()
        .map(|row| row.try_get(0))
        .collect::<Result<_, _>>()?;
    let names = Setting::ALL.into_iter().map(Setting::name);
    let names = names.filter(|name| saved.contains(name));
    Ok(names.map(str::to_owned).collect())
}

/// Holds the member's place in the Space until the transaction ends. Everything that writes a
/// setting takes it before it picks a copy, so no write lands in one that was just replaced.
pub async fn lock_settings(tx: &Transaction, actor: &Actor) -> Result<(), Error> {
    let sql = r#"SELECT 1 FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2 FOR UPDATE"#;
    let found = tx.first(sql, &[&actor.space_id, &actor.user_id]).await?;
    match found {
        Some(_) => Ok(()),
        None => Err(Failure::new("Space membership not found").into()),
    }
}

/// Starts or ends a Space's own copy of a setting. It starts as the member's account has it, and
/// ending it drops the copy, so nothing old stays. Credentials start empty: a Space's vault holds
/// only what was saved for it, and that goes when it ends.
pub async fn set(
    db: &Scoped,
    actor: &Actor,
    setting: Setting,
    enabled: bool,
) -> Result<Vec<String>, Error> {
    let options = Options {
        isolation: Isolation::Serializable,
        ..Options::default()
    };
    retry_conflicts(|| async {
        let tx = db.begin(options).await?;
        lock_settings(&tx, actor).await?;
        let before = saved(&tx, actor).await?;
        if before.iter().any(|name| name == setting.name()) == enabled {
            tx.commit().await?;
            return Ok(before);
        }
        clear(&tx, actor, setting).await?;
        let sql = if enabled {
            copy(&tx, actor, setting).await?;
            r#"INSERT INTO "space_setting_overrides" ("spaceId", "userId", "setting", "createdAt") VALUES ($1, $2, $3, $4)"#
        } else {
            r#"DELETE FROM "space_setting_overrides"
                WHERE "spaceId" = $1 AND "userId" = $2 AND "setting" = $3 AND $4::timestamp IS NOT NULL"#
        };
        let params: [&dyn Param; 4] = [
            &actor.space_id,
            &actor.user_id,
            &setting.name(),
            &Timestamp::now(),
        ];
        tx.execute(sql, &params).await?;
        let after = saved(&tx, actor).await?;
        tx.commit().await?;
        Ok(after)
    })
    .await
}

async fn clear(tx: &Transaction, actor: &Actor, setting: Setting) -> Result<(), Error> {
    let tables: &[(&str, &str)] = match setting {
        Setting::Models => &[("space_model_role_choices", "userId")],
        Setting::Voice => &[("space_voice_preferences", "userId")],
        Setting::Credentials => &[("vault_credentials", "userId")],
        Setting::Confirmations => &[
            ("action_approval_rules", "createdByUserId"),
            ("action_auto_review_preferences", "userId"),
        ],
    };
    for (table, person) in tables {
        let sql = format!(r#"DELETE FROM "{table}" WHERE "spaceId" = $1 AND "{person}" = $2"#);
        tx.execute(&sql, &[&actor.space_id, &actor.user_id]).await?;
    }
    Ok(())
}

async fn copy(tx: &Transaction, actor: &Actor, setting: Setting) -> Result<(), Error> {
    let (space, user) = (&actor.space_id, &actor.user_id);
    match setting {
        Setting::Credentials => {}
        Setting::Models => {
            let sql = r#"INSERT INTO "space_model_role_choices" ("spaceId", "userId", "role", "position", "provider",
                    "modelId", "thinkingLevel", "creditOfferingId", "credentialId")
                SELECT $1, "userId", "role", "position", "provider", "modelId", "thinkingLevel", "creditOfferingId", "credentialId"
                FROM "user_model_role_choices" WHERE "userId" = $2"#;
            tx.execute(sql, &[space, user]).await?;
        }
        Setting::Voice => {
            let ids = ids(tx, "user_voice_preferences", user).await?;
            let sql = r#"INSERT INTO "space_voice_preferences" ("id", "spaceId", "userId", "credentialId", "voiceId",
                    "speechModel", "realtimeModel", "isDefault", "createdAt", "updatedAt")
                SELECT ($3::text[])[row_number() OVER ()], $1, "userId", "credentialId", "voiceId", "speechModel",
                    "realtimeModel", "isDefault", $4, $4
                FROM "user_voice_preferences" WHERE "userId" = $2"#;
            tx.execute(sql, &[space, user, &ids, &Timestamp::now()])
                .await?;
        }
        Setting::Confirmations => {
            let rules = ids(tx, "user_action_approval_rules", user).await?;
            let sql = r#"INSERT INTO "action_approval_rules" ("id", "spaceId", "createdByUserId", "effect", "matchKind",
                    "matchValue", "createdAt")
                SELECT ($3::text[])[row_number() OVER ()], $1, "userId", "effect", "matchKind", "matchValue", $4
                FROM "user_action_approval_rules" WHERE "userId" = $2"#;
            tx.execute(sql, &[space, user, &rules, &Timestamp::now()])
                .await?;
            let sql = r#"INSERT INTO "action_auto_review_preferences" ("id", "spaceId", "userId", "enabled", "skipApprovals",
                    "createdAt", "updatedAt")
                SELECT $3, $1, "userId", "enabled", "skipApprovals", $4, $4
                FROM "user_action_auto_review_preferences" WHERE "userId" = $2"#;
            let id = row_id::create()?;
            tx.execute(sql, &[space, user, &id, &Timestamp::now()])
                .await?;
        }
    }
    Ok(())
}

/// A new id for each row the person has in `table`.
async fn ids(tx: &Transaction, table: &str, user_id: &str) -> Result<Vec<String>, Error> {
    let sql = format!(r#"SELECT 1 FROM "{table}" WHERE "userId" = $1"#);
    let rows = tx.rows(&sql, &[&user_id]).await?;
    let ids = rows.iter().map(|_| row_id::create());
    Ok(ids.collect::<Result<_, _>>()?)
}
