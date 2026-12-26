//! Removes tool servers with their credentials and the cards that asked for them. Mirrors
//! `packages/adapters/src/mcp/mcp-server-removal.ts`.

use rakazo_contract::value::Value;
use rakazo_db::query::{Queries, Transaction, retry_conflicts};
use rakazo_db::value::Param;

use super::cards::{CARD, Told, hold_messages, tell};
use super::own_server;
use crate::auth::session::Actor;
use crate::organizations::{item_in, lock, managed};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::blocks::kind;
use crate::threads::messages::Reader;
use crate::threads::write::Row;
use crate::threads::{Event, append, locking};

/// How many messages are read at once.
const AT_ONCE: usize = 100;

/// What is removed, which belongs to one owner.
#[derive(Default)]
pub struct Doomed {
    pub servers: Vec<String>,
    pub secrets: Vec<String>,
    /// The organization they are of, or nothing for the member's own.
    pub organization: Option<String>,
}

impl Doomed {
    fn is_asked_for(&self, block: &Value) -> bool {
        let server = block.at("serverId").as_str();
        kind(block) == Some(CARD)
            && server.is_some_and(|id| self.servers.iter().any(|own| own == id))
            && block.at("status").as_str() != Some("dismissed")
    }

    /// Turns down every card that asks for these servers, also those nobody answered.
    async fn dismiss_cards(&self, call: &Call, tx: &Transaction) -> Result<Vec<Told>, Error> {
        let sql = r#"SELECT m."id", m."threadId" FROM "messages" AS m JOIN "threads" AS thread ON thread."id" = m."threadId"
            WHERE m."blocks" @> '[{"kind": "mcp_approval"}]' AND CASE WHEN $2::text IS NULL THEN thread."spaceId" = $1
                    ELSE thread."spaceId" IN (SELECT "id" FROM "spaces" WHERE "organizationId" = $2) END
                AND EXISTS (SELECT FROM jsonb_array_elements(
                        CASE WHEN jsonb_typeof(m."blocks") = 'array' THEN m."blocks" ELSE '[]' END) AS block
                    WHERE block ->> 'kind' = 'mcp_approval' AND block ->> 'serverId' = ANY($3)
                        AND block ->> 'status' IS DISTINCT FROM 'dismissed')"#;
        let space = &call.actor.space_id;
        let params: [&dyn Param; 3] = [space, &self.organization, &self.servers];
        let cards = tx.rows(sql, &params).await?;
        let texts = |index| cards.iter().map(move |row| Ok(row.try_get(index)?));
        let messages = texts(0).collect::<Result<Vec<String>, Error>>()?;
        let threads = texts(1).collect::<Result<Vec<String>, Error>>()?;
        if messages.is_empty() {
            return Ok(Vec::new());
        }
        hold_messages(tx, &threads, &messages).await?;
        let mut told = Vec::new();
        for (messages, threads) in messages.chunks(AT_ONCE).zip(threads.chunks(AT_ONCE)) {
            let sql = r#"SELECT m."id", m."seq", m."blocks", m."threadId", thread."spaceId", COALESCE(m."botId", thread."botId")
                FROM "messages" AS m JOIN "threads" AS thread ON thread."id" = m."threadId"
                WHERE m."id" = ANY($1) AND m."threadId" = ANY($2) ORDER BY m."threadId", m."id""#;
            for row in tx.rows(sql, &[&messages, &threads]).await? {
                let (id, thread): (String, String) = (row.try_get(0)?, row.try_get(3)?);
                let space: &str = row.try_get(4)?;
                let reader = Reader {
                    services: &call.services,
                    space,
                    thread: &thread,
                    viewer: &call.actor.user_id,
                };
                let stored = Row::open(&reader, id.clone(), row.try_get(1)?, row.try_get(2)?);
                let message = stored.await?;
                message.blocks(&reader);
                let change = message.change(tx, &reader, |_, block| {
                    let card = block.as_object().filter(|_| self.is_asked_for(block))?;
                    let mut card = card.clone();
                    card.insert("status", "dismissed");
                    Some(card.into())
                });
                let (blocks, bot) = (change.await?, row.try_get::<_, Option<&str>>(5)?);
                if let (Some(blocks), Some(bot)) = (blocks, bot) {
                    let kind = "thread.message.updated";
                    let event = Event::of_message((space, &thread, bot), kind, (&id, blocks));
                    let seq = append(&call.services.db, tx, event).await?;
                    told.push(Told { thread, seq });
                }
            }
        }
        Ok(told)
    }

    /// Removes them. All chats they are asked for in are held before, in the order everyone takes
    /// them. Answers what to tell once this is committed.
    pub async fn remove(&self, call: &Call, tx: &Transaction) -> Result<Vec<Told>, Error> {
        if self.servers.is_empty() {
            return Ok(Vec::new());
        }
        let Actor { user_id, space_id } = &call.actor;
        let told = match &self.organization {
            Some(organization) => {
                let system = tx.elevate("dismiss cards for a removed organization connector");
                let system = system.await?;
                let sql = r#"SELECT "id" FROM "mcp_servers" WHERE "id" = ANY($1) AND "organizationId" = $2
                    ORDER BY "id" FOR UPDATE"#;
                tx.execute(sql, &[&self.servers, organization]).await?;
                let told = self.dismiss_cards(call, tx).await?;
                system.restore().await?;
                told
            }
            None => {
                // Who adds an account of one of them takes this first as well. The accounts lose
                // what they are of, also those in the member's other Spaces.
                lock(tx, &format!("names:mcpServer:{user_id}")).await?;
                let reason = "lock the owner's connectors and linked accounts before deletion";
                let system = tx.elevate(reason).await?;
                let sql = r#"SELECT "id" FROM "mcp_servers"
                    WHERE "userId" = $2 AND ("id" = ANY($1) OR "accountOfId" = ANY($1)) ORDER BY "id" FOR UPDATE"#;
                tx.execute(sql, &[&self.servers, user_id]).await?;
                system.restore().await?;
                self.dismiss_cards(call, tx).await?
            }
        };
        let sql = r#"DELETE FROM "mcp_servers" WHERE "id" = ANY($1)"#;
        if tx.execute(sql, &[&self.servers]).await? != self.servers.len() as u64 {
            return Err(Error::Missing);
        }
        let sql = format!(
            r#"DELETE FROM "secrets" AS secret WHERE secret."id" = ANY($3) AND (secret."userId" = $2 OR {})"#,
            item_in("secret", "$1", "$2")
        );
        tx.execute(&sql, &[space_id, user_id, &self.secrets])
            .await?;
        Ok(told)
    }
}

/// Removes one of the member's servers here, or one that the organization they manage shares.
pub async fn remove(call: &Call, id: &str) -> Result<(), Error> {
    let Actor { user_id, space_id } = &call.actor;
    let organization = managed(&call.db, &call.actor).await?;
    let sql = format!(
        r#"SELECT item."secretId", item."organizationId" FROM "mcp_servers" AS item
        WHERE item."id" = $3 AND ({} OR item."organizationId" = $4)"#,
        own_server("item")
    );
    let params: [&dyn Param; 4] = [space_id, user_id, &id, &organization];
    let row = call.db.first(&sql, &params).await?.ok_or(Error::Missing)?;
    let doomed = Doomed {
        servers: vec![id.to_owned()],
        secrets: row.try_get::<_, Option<String>>(0)?.into_iter().collect(),
        organization: row.try_get(1)?,
    };
    let removed = retry_conflicts(async || {
        let tx = call.db.begin(locking()).await?;
        let told = doomed.remove(call, &tx).await?;
        tx.commit().await?;
        Ok::<_, Error>(told)
    });
    tell(call, &removed.await?);
    Ok(())
}
