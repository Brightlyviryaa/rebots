//! Whether something can check a member's actions before they are asked about. Mirrors
//! `loadAutoReviewSettings` in `apps/api/src/routes/account.ts`.

use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::deployment::review_model;
use super::{Connections, OWN_ALLOWED, has_credits, role};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::overrides::Holder;

/// The account's page asks about the account's own model, a Space about the one that applies there.
pub async fn available(call: &Call, holder: Option<Holder>) -> Result<bool, Error> {
    let (db, actor) = (&call.db, &call.actor);
    let asked = holder.filter(|holder| *holder == Holder::Account);
    let role = role(db, actor, "approval", asked).await?;
    let models = &call.services.site.models;
    let own = role.primary.is_some();
    let checker = models.checker.as_ref().filter(|_| !own);
    // The server's own checker runs on its own key, or on a connection of the member's to it.
    let configured = checker.is_some_and(|checker| checker.configured);
    let choices: Vec<_> = role.primary.into_iter().chain(role.backups).collect();
    let connections = Connections::new(call, db);
    if choices.is_empty() {
        if configured {
            return Ok(true);
        }
        if let Some(checker) = checker {
            let sql = format!(
                r#"SELECT 1 FROM "user_model_credentials" WHERE "userId" = $2 AND "provider" = $3 AND {OWN_ALLOWED}"#
            );
            let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &checker.provider];
            if db.first(&sql, &params).await?.is_some() {
                return Ok(true);
            }
        }
    }
    for choice in &choices {
        let found = match &choice.credential {
            Some(id) => connections.by_id(id, None).await?,
            None => {
                let model = Some(choice.model.as_str());
                connections.choose(&choice.provider, model).await?
            }
        };
        if found.is_some() {
            return Ok(true);
        }
    }
    if configured {
        return Ok(true);
    }
    for choice in &choices {
        if has_credits(db, actor, models, &choice.provider).await? {
            return Ok(true);
        }
    }
    // Without a checker of their own, the small model of the member's main provider checks.
    if own {
        return Ok(false);
    }
    let main = connections.main(asked).await?;
    Ok(
        main.is_some_and(|main| {
            main.connection.is_some() && review_model(&main.provider).is_some()
        }),
    )
}
