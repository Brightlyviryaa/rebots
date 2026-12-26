//! The bot that someone's first Space starts with. Mirrors `apps/api/src/account/first-bot.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::prompt_focus;
use crate::bots::create::{New, create, is_locked};
use crate::bots::intro;
use crate::models::bot::Saved;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;

const NAME: &str = "Chief";
/// Orange, as everyone's first one is.
const COLOR: &str = "#FF781C";

/// The Space's first bot, which is made only for someone who never had a chat in a Space of theirs.
/// Whoever put their bots away, or adds a Space later, starts empty.
pub async fn ensure(call: &Call) -> Result<Option<String>, Error> {
    if let Some(found) = existing(call).await? {
        return Ok(Some(found));
    }
    match make(call).await? {
        // Another tab may have made it between the two reads, and then its chat is what was found.
        None => existing(call).await,
        made => Ok(made),
    }
}

async fn existing(call: &Call) -> Result<Option<String>, Error> {
    // One from before bots had a key is known by its name.
    let sql = r#"SELECT "id" FROM "bots" WHERE "spaceId" = $1 AND "archivedAt" IS NULL
        AND ("spawnKey" = $2 OR "name" = $3)
        ORDER BY "spawnKey" IS NOT DISTINCT FROM $2 DESC, "createdAt" LIMIT 1"#;
    let params: [&dyn Param; 3] = [&call.actor.space_id, &intro::FIRST, &NAME];
    let row = call.db.first(sql, &params).await?;
    Ok(row.map(|row| row.try_get(0)).transpose()?)
}

/// Whether this Space, or one the person made and still belongs to, ever held a chat. Only that is
/// read of the other Spaces, never what they hold.
async fn chatted(call: &Call) -> Result<bool, Error> {
    let reason = "first bot checks the person's own Spaces for chats";
    let sql = r#"WITH own AS (
            SELECT $1 AS "id" UNION SELECT space."id" FROM "spaces" AS space WHERE space."createdByUserId" = $2
                AND EXISTS (SELECT 1 FROM "space_members" WHERE "spaceId" = space."id" AND "userId" = $2)
        )
        SELECT EXISTS (SELECT 1 FROM "bots" JOIN own ON own."id" = "spaceId")
            OR EXISTS (SELECT 1 FROM "chat_groups" JOIN own ON own."id" = "spaceId")
            OR EXISTS (SELECT 1 FROM "bot_deletions" JOIN own ON own."id" = "spaceId")"#;
    let system = call.services.db.system(reason);
    let params: [&dyn Param; 2] = [&call.actor.space_id, &call.actor.user_id];
    let row = system.first(sql, &params).await?.ok_or(Error::Missing)?;
    Ok(row.try_get(0)?)
}

async fn make(call: &Call) -> Result<Option<String>, Error> {
    if chatted(call).await? {
        return Ok(None);
    }
    let new = New {
        id: None,
        key: Some(intro::FIRST),
        name: NAME,
        description: "",
        instructions: "",
        heard: true,
        checks_in: None,
        manages_fleet: None,
        reply_mode: None,
        private: false,
        avatar: Some(COLOR),
        family: None,
        style: None,
        dedicated: None,
        model: Saved::default(),
        disabled: &[],
    };
    let bot = match create(call, &new).await {
        Err(error) if is_locked(&error) => return Ok(None),
        made => made?,
    };
    // The question waits for a greeting that is recorded already, so the chat never opens with both.
    let log = &call.services.log;
    let greeting = async { intro::begin(call, &bot).await.map_err(Error::into_failure) };
    log.best_effort("first bot intro run", greeting).await;
    let id = given(&bot, "id");
    let asked: Value = Object::from_iter([("botId", id)]).into();
    let question = async {
        prompt_focus(call, &asked)
            .await
            .map_err(Error::into_failure)
    };
    log.best_effort("first bot focus prompt", question).await;
    Ok(Some(id.to_owned()))
}
