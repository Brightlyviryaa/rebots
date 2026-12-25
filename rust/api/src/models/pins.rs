//! What still runs a model that a member is about to give up. Mirrors `dynamicModelPins` and
//! `refuseModelPins` in `apps/api/src/bots/model-pins.ts`.

use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::catalog::COMPATIBLE;
use super::roles::bad;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::overrides::{Holder, Setting};

/// Refuses to give up a model of a server of the member's own while a bot, a routine or a list of
/// models still runs it, in any Space. The main model of the settings in use here does not count,
/// as it is what is being replaced.
pub async fn refuse(call: &Call, model: &str) -> Result<(), Error> {
    let actor = &call.actor;
    let used = Holder::in_use(&call.db, actor, Setting::Models, None).await?;
    let system = call
        .services
        .db
        .system("model pins across the account's Spaces");
    let mut names: Vec<String> = Vec::new();
    for sql in [
        r#"SELECT "name" FROM "bots" WHERE "userId" = $1 AND "modelId" = $2
            AND "modelProvider" = $3 AND "archivedAt" IS NULL"#,
        r#"SELECT "name" FROM "routines" WHERE "userId" = $1 AND "modelId" = $2
            AND "modelProvider" = $3 AND EXISTS (SELECT 1 FROM "bots"
                WHERE "bots"."id" = "routines"."botId" AND "bots"."archivedAt" IS NULL)"#,
    ] {
        let params: [&dyn Param; 3] = [&actor.user_id, &model, &COMPATIBLE];
        for row in system.rows(sql, &params).await? {
            let name: String = row.try_get(0)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let sql = r#"SELECT 1 FROM "user_model_role_choices" WHERE "userId" = $1 AND "modelId" = $2
            AND "provider" = $3 AND NOT ($5 AND "role" = 'main' AND "position" = 0)
        UNION ALL SELECT 1 FROM "space_model_role_choices" AS choice WHERE "userId" = $1
            AND "modelId" = $2 AND "provider" = $3
            AND NOT (NOT $5 AND "spaceId" = $4 AND "role" = 'main' AND "position" = 0)
            AND EXISTS (SELECT 1 FROM "space_setting_overrides" AS own WHERE own."userId" = $1
                AND own."spaceId" = choice."spaceId" AND own."setting" = 'models')
        LIMIT 1"#;
    let of_account = used == Holder::Account;
    let params: [&dyn Param; 5] = [
        &actor.user_id,
        &model,
        &COMPATIBLE,
        &actor.space_id,
        &of_account,
    ];
    let backup = "backup models";
    if system.first(sql, &params).await?.is_some() && !names.iter().any(|name| name == backup) {
        names.push(backup.into());
    }
    if names.is_empty() {
        return Ok(());
    }
    let names = names.join(", ");
    Err(bad(format!(
        "In use by {names}. Pick another model for them first."
    )))
}
