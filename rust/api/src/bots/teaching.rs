//! While a person shows a bot how something is done, nothing else goes on in the chat. Mirrors
//! `teachingHoldsChat` in `apps/api/src/bots/taught-skills.ts`.

use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use crate::auth::session::Actor;
use crate::rpc::error::{Error, Refused};

pub async fn holds_chat(db: &impl Queries, actor: &Actor, bot: &str) -> Result<bool, Error> {
    let sql = r#"SELECT 1 FROM "taught_skills" AS lesson JOIN "bots" AS bot ON bot."id" = lesson."botId"
        WHERE lesson."spaceId" = $1 AND lesson."botId" = $2 AND lesson."status" = 'recording'
            AND (lesson."userId" = $3 OR bot."conversationMode" <> 'private') LIMIT 1"#;
    let params: [&dyn Param; 3] = [&actor.space_id, &bot, &actor.user_id];
    Ok(db.first(sql, &params).await?.is_some())
}

pub async fn assert_over(db: &impl Queries, actor: &Actor, bot: &str) -> Result<(), Error> {
    match holds_chat(db, actor, bot).await? {
        true => Err(Refused::new("CONFLICT", 409, "Stop teaching first").into()),
        false => Ok(()),
    }
}
