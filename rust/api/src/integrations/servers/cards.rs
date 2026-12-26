//! Cards on which a bot asks for a tool server. Mirrors
//! `apps/api/src/integrations/mcp-approval.ts` and `packages/db/src/threads/approval-locks.ts`.

use std::collections::HashMap;

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::server_in;
use crate::auth::session::Actor;
use crate::organizations::lock;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::blocks::kind;
use crate::threads::messages::Reader;
use crate::threads::target::Target;
use crate::threads::write::Row;
use crate::threads::{Event, append};

pub const CARD: &str = "mcp_approval";
/// How many chats, and how many of their messages, are looked through at once.
const AT_ONCE: usize = 100;

/// An event that chats hear of once the change is committed.
pub struct Told {
    pub thread: String,
    pub seq: i32,
}

/// Tells everyone who reads these chats.
pub fn tell(call: &Call, events: &[Told]) {
    for event in events {
        call.services
            .signals
            .thread_changed(&event.thread, event.seq);
    }
}

/// Only who asked for a server answers for it, whoever it belongs to.
fn not_yours() -> Error {
    let message = "Only the person who asked can answer this card.";
    ClientError::new(Kind::Forbidden, message).into()
}

/// The cards that a decision changes.
#[derive(Clone, Copy)]
enum Which {
    Open,
    Unconnected,
    Connected,
}

impl Which {
    fn takes(self, card: &Value) -> bool {
        let status = card.at("status").as_str();
        match self {
            Self::Open => !matches!(status, Some("connected" | "dismissed")),
            Self::Unconnected => status != Some("connected"),
            Self::Connected => status == Some("connected"),
        }
    }
}

/// Whose cards get another status.
struct Change<'a> {
    bot: &'a str,
    server: &'a str,
    which: Which,
    status: &'static str,
    /// The message of the card that was answered.
    message: Option<&'a str>,
}

impl Change<'_> {
    fn is_about(&self, block: &Value) -> bool {
        kind(block) == Some(CARD) && block.at("serverId").as_str() == Some(self.server)
    }

    fn takes(&self, block: &Value) -> bool {
        self.is_about(block) && self.which.takes(block)
    }

    /// The card with its new status, when it is to have one.
    fn answered(&self, block: &Value) -> Option<Value> {
        let card = block.as_object().filter(|_| self.takes(block))?;
        let mut card = card.clone();
        card.insert("status", self.status);
        Some(card.into())
    }
}

#[derive(Default)]
struct Outcome {
    events: Vec<Told>,
    changed: usize,
    dismissed: bool,
    connected: bool,
    /// Whether another member's card is still to be answered.
    waits_for_others: bool,
    /// Whether the card that was answered is among those that changed.
    answered: bool,
}

impl Outcome {
    fn note(&mut self, card: &Value) {
        match card.at("status").as_str() {
            Some("dismissed") => self.dismissed = true,
            Some("connected") => self.connected = true,
            _ => {}
        }
    }
}

/// A message with a card that is to change.
struct Card {
    message: String,
    thread: String,
    /// The bot whose chat it is, which a group has none of.
    owner: Option<String>,
    bot: Option<String>,
    run: Option<String>,
}

/// The message after which reading goes on.
struct After {
    thread: String,
    created: Timestamp,
    message: String,
}

/// Holds these chats until the transaction ends. Everything that changes them takes them in the
/// same order.
async fn hold_threads(tx: &Transaction, threads: &[String]) -> Result<(), Error> {
    let sql = r#"SELECT "id" FROM "threads" WHERE "id" = ANY($1) ORDER BY "id" FOR NO KEY UPDATE"#;
    tx.execute(sql, &[&threads]).await?;
    Ok(())
}

/// Holds these messages and their chats, as whoever adds to a chat or prunes it does.
pub async fn hold_messages(
    tx: &Transaction,
    threads: &[String],
    messages: &[String],
) -> Result<(), Error> {
    hold_threads(tx, threads).await?;
    let sql = r#"SELECT "id" FROM "messages" WHERE "id" = ANY($1) AND "threadId" = ANY($2)
        ORDER BY "id" FOR UPDATE"#;
    tx.execute(sql, &[&messages, &threads]).await?;
    Ok(())
}

impl Change<'_> {
    /// The next messages with a card to change. What the others say of the decision is noted.
    async fn page(
        &self,
        call: &Call,
        tx: &Transaction,
        (threads, after): (&[String], Option<After>),
        outcome: &mut Outcome,
    ) -> Result<(Vec<Card>, Option<After>), Error> {
        let sql = r#"SELECT m."id", m."threadId", m."createdAt", m."seq", m."botId", m."runId", m."blocks", thread."botId",
                EXISTS (SELECT 1 FROM "runs" WHERE "id" = m."runId" AND "threadId" = m."threadId" AND "userId" <> $3)
            FROM "messages" AS m JOIN "threads" AS thread ON thread."id" = m."threadId"
            WHERE m."threadId" = ANY($1) AND m."blocks" @> '[{"kind": "mcp_approval"}]'
                AND (m."botId" IS NULL OR m."botId" = $2)
                AND ($4::text IS NULL OR m."threadId" > $4
                    OR (m."threadId" = $4 AND (m."createdAt", m."id") < ($5, $6)))
            ORDER BY m."threadId", m."createdAt" DESC, m."id" DESC LIMIT $7"#;
        let (thread, created, message) = after
            .map(|after| (after.thread, after.created, after.message))
            .map_or((None, None, None), |(thread, created, message)| {
                (Some(thread), Some(created), Some(message))
            });
        let most = i64::try_from(AT_ONCE).unwrap_or(i64::MAX);
        let user = &call.actor.user_id;
        let params: [&dyn Param; 7] = [
            &threads,
            &self.bot,
            user,
            &thread,
            &created,
            &message,
            &(most + 1),
        ];
        let mut rows = tx.rows(sql, &params).await?;
        let goes_on = rows.len() > AT_ONCE;
        rows.truncate(AT_ONCE);
        let last = rows.last().filter(|_| goes_on);
        let next = last.map(|row| {
            Ok::<_, Error>(After {
                message: row.try_get(0)?,
                thread: row.try_get(1)?,
                created: row.try_get(2)?,
            })
        });
        let next = next.transpose()?;
        let mut cards = Vec::new();
        for row in &rows {
            let card = Card {
                message: row.try_get(0)?,
                thread: row.try_get(1)?,
                bot: row.try_get(4)?,
                run: row.try_get(5)?,
                owner: row.try_get(7)?,
            };
            let reader = Reader::of(call, &card.thread);
            let stored = Row::open(
                &reader,
                card.message.clone(),
                row.try_get(3)?,
                row.try_get(6)?,
            );
            let blocks = stored.await?.blocks(&reader);
            let mut own = blocks.all.iter().filter(|block| self.is_about(block));
            if row.try_get(8)? {
                let waits = !blocks.intact || own.any(|card| self.which.takes(card));
                outcome.waits_for_others |= waits;
            } else if own.clone().any(|card| self.which.takes(card)) {
                cards.push(card);
            } else {
                own.for_each(|card| outcome.note(card));
            }
        }
        Ok((cards, next))
    }

    /// Changes these cards, unless their messages did meanwhile.
    async fn apply(
        &self,
        call: &Call,
        tx: &Transaction,
        cards: Vec<Card>,
        outcome: &mut Outcome,
    ) -> Result<(), Error> {
        if cards.is_empty() {
            return Ok(());
        }
        let threads: Vec<String> = cards.iter().map(|card| card.thread.clone()).collect();
        let messages: Vec<String> = cards.iter().map(|card| card.message.clone()).collect();
        hold_messages(tx, &threads, &messages).await?;
        let sql = r#"SELECT m."id", m."seq", m."threadId", m."botId", m."runId", m."blocks" FROM "messages" AS m
            WHERE m."id" = ANY($1) AND m."threadId" = ANY($2)
            ORDER BY m."threadId", m."createdAt" DESC, m."id" DESC"#;
        let rows = tx.rows(sql, &[&messages, &threads]).await?;
        let mut cards: HashMap<String, Card> = cards
            .into_iter()
            .map(|card| (card.message.clone(), card))
            .collect();
        for row in &rows {
            let id: String = row.try_get(0)?;
            let Some(card) = cards.remove(&id) else {
                continue;
            };
            let bot: Option<String> = row.try_get(3)?;
            if row.try_get::<_, &str>(2)? != card.thread
                || bot != card.bot
                || row.try_get::<_, Option<String>>(4)? != card.run
            {
                continue;
            }
            let reader = Reader::of(call, &card.thread);
            let message = Row::open(&reader, id.clone(), row.try_get(1)?, row.try_get(5)?).await?;
            let blocks = message.blocks(&reader).all;
            let own = blocks.iter().filter(|block| self.is_about(block));
            own.for_each(|card| outcome.note(card));
            let change = message.change(tx, &reader, |_, block| self.answered(block));
            let Some(blocks) = change.await? else {
                continue;
            };
            outcome.answered |= self.message == Some(id.as_str());
            outcome.changed += 1;
            let bot = bot.as_deref().or(card.owner.as_deref()).unwrap_or(self.bot);
            let chat = (call.actor.space_id.as_str(), card.thread.as_str(), bot);
            let event = Event::of_message(chat, "thread.message.updated", (&id, blocks));
            let seq = append(&call.services.db, tx, event).await?;
            outcome.events.push(Told {
                thread: card.thread,
                seq,
            });
        }
        Ok(())
    }

    /// Changes every card in these chats that it is for.
    async fn make(
        &self,
        call: &Call,
        tx: &Transaction,
        threads: &[String],
    ) -> Result<Outcome, Error> {
        let mut outcome = Outcome::default();
        for threads in threads.chunks(AT_ONCE) {
            let mut after = None;
            loop {
                let (cards, next) = self.page(call, tx, (threads, after), &mut outcome).await?;
                self.apply(call, tx, cards, &mut outcome).await?;
                if next.is_none() {
                    break;
                }
                after = next;
            }
        }
        // The answered card may be pruned meanwhile. Another copy of it does not stand for it.
        if self.message.is_some() && !outcome.answered {
            return Err(Error::Missing);
        }
        Ok(outcome)
    }
}

/// The member's chats with the bot, and the groups it wrote in. With a server, only those with a
/// card that says it is connected.
async fn threads_of(
    db: &impl Queries,
    actor: &Actor,
    bot: &str,
    connected: Option<&str>,
) -> Result<Vec<String>, Error> {
    let sql = r#"SELECT thread."id" FROM "threads" AS thread WHERE thread."spaceId" = $1
            AND (thread."botId" = $3 OR (thread."memberBotId" = $3 AND thread."memberUserId" = $2)
                OR (thread."groupId" IS NOT NULL AND EXISTS (
                    SELECT 1 FROM "messages" WHERE "threadId" = thread."id" AND "botId" = $3)))
            AND ($4::jsonb IS NULL OR EXISTS (
                SELECT 1 FROM "messages" WHERE "threadId" = thread."id" AND "blocks" @> $4))
        ORDER BY thread."id""#;
    let card = connected.map(
        |server| serde_json::json!([{ "kind": CARD, "serverId": server, "status": "connected" }]),
    );
    let params: [&dyn Param; 4] = [&actor.space_id, &actor.user_id, &bot, &card];
    let rows = db.rows(sql, &params).await?;
    rows.iter().map(|row| Ok(row.try_get(0)?)).collect()
}

/// Keeps the member's bots from being given servers, or losing them, until the transaction ends.
pub async fn lock_assignments(tx: &Transaction, actor: &Actor) -> Result<(), Error> {
    let Actor { user_id, space_id } = actor;
    lock(tx, &format!("mcp-assignments:{space_id}:{user_id}")).await
}

/// Keeps these servers from being removed. Whoever removes one also takes it before its chats.
pub async fn lock_servers(
    tx: &Transaction,
    actor: &Actor,
    servers: &[String],
) -> Result<(), Error> {
    let sql = r#"SELECT "id" FROM "mcp_servers" WHERE "id" = ANY($1) AND ("userId" = $2
            OR "organizationId" IN (SELECT "organizationId" FROM "spaces" WHERE "id" = $3))
        ORDER BY "id" FOR SHARE"#;
    let params: [&dyn Param; 3] = [&servers, &actor.user_id, &actor.space_id];
    tx.execute(sql, &params).await?;
    Ok(())
}

/// What a member decided about a server that a bot asked for.
pub struct Answer<'a> {
    pub bot: &'a str,
    pub server: &'a str,
    /// The chat whose cards it answers. Without one it answers all of them.
    pub thread: Option<&'a str>,
    /// The message of the card it was made on.
    pub message: Option<&'a str>,
    /// Whether the bot may use the server.
    pub connects: bool,
}

pub struct Decided {
    pub events: Vec<Told>,
    /// Whether the bot can be given the server: not when the card was turned down before.
    pub assigns: bool,
    /// Whether it answered a card, rather than repeating an answer.
    pub resolved: bool,
}

impl Answer<'_> {
    /// The chats with cards to answer. A server the member cannot use has none.
    pub async fn threads(&self, call: &Call) -> Result<Vec<String>, Error> {
        let (space, user) = (&call.actor.space_id, &call.actor.user_id);
        let sql = format!(
            r#"SELECT 1 FROM "mcp_servers" AS item WHERE item."id" = $3 AND {}"#,
            server_in("item")
        );
        if call
            .db
            .first(&sql, &[space, user, &self.server])
            .await?
            .is_none()
        {
            return Ok(Vec::new());
        }
        let Some(thread) = self.thread else {
            return threads_of(&call.db, &call.actor, self.bot, None).await;
        };
        let sql = r#"SELECT thread."groupId" IS NOT NULL, COALESCE(thread."botId" = $4, false)
                OR COALESCE(thread."memberBotId" = $4 AND thread."memberUserId" = $3, false)
                OR EXISTS (SELECT 1 FROM "chat_group_members" WHERE "groupId" = thread."groupId" AND "botId" = $4)
            FROM "threads" AS thread WHERE thread."id" = $1 AND thread."spaceId" = $2"#;
        let params: [&dyn Param; 4] = [&thread, space, user, &self.bot];
        let row = call.db.first(sql, &params).await?;
        let (is_group, is_of_bot) = match &row {
            Some(row) => (row.try_get(0)?, row.try_get(1)?),
            None => (false, false),
        };
        if is_of_bot {
            return Ok(vec![thread.to_owned()]);
        }
        // A bot that left a group leaves its card there. It still has to be a bot of this Space.
        let asked: Object = [("botId", self.bot)].into_iter().collect();
        match Target::get_any(call, &asked.into()).await {
            Err(Error::Missing) => Ok(Vec::new()),
            Err(error) => Err(error),
            Ok(_) if is_group => Ok(vec![thread.to_owned()]),
            Ok(_) => Ok(Vec::new()),
        }
    }

    /// What the card that was answered says now. Another member's is refused.
    async fn card(
        &self,
        call: &Call,
        db: &impl Queries,
        (threads, message): (&[String], &str),
    ) -> Result<Value, Error> {
        let sql = r#"SELECT m."threadId", m."seq", m."blocks", m."botId" IS NULL OR m."botId" = $3,
                EXISTS (SELECT 1 FROM "runs" WHERE "id" = m."runId" AND "threadId" = m."threadId" AND "userId" <> $4)
            FROM "messages" AS m WHERE m."id" = $1 AND m."threadId" = ANY($2)"#;
        let params: [&dyn Param; 4] = [&message, &threads, &self.bot, &call.actor.user_id];
        let row = db.first(sql, &params).await?.ok_or(Error::Missing)?;
        let thread: String = row.try_get(0)?;
        let reader = Reader::of(call, &thread);
        let stored = Row::open(
            &reader,
            message.to_owned(),
            row.try_get(1)?,
            row.try_get(2)?,
        );
        let blocks = stored.await?.blocks(&reader).all;
        let change = self.change(Which::Open);
        let mut cards = blocks.iter().filter(|block| change.is_about(block));
        let open = cards.clone().find(|card| Which::Open.takes(card));
        let card = open.or_else(|| cards.next()).ok_or(Error::Missing)?;
        if !row.try_get::<_, bool>(3)? {
            return Err(Error::Missing);
        }
        match row.try_get(4)? {
            true => Err(not_yours()),
            false => Ok(card.clone()),
        }
    }

    /// Refuses a card that the member cannot answer.
    pub async fn check(&self, call: &Call) -> Result<(), Error> {
        let threads = self.threads(call).await?;
        let message = self.message.unwrap_or_default();
        self.card(call, &call.db, (&threads, message)).await?;
        Ok(())
    }

    fn change(&self, which: Which) -> Change<'_> {
        Change {
            bot: self.bot,
            server: self.server,
            which,
            status: if self.connects {
                "connected"
            } else {
                "dismissed"
            },
            message: self.message,
        }
    }

    /// Answers every open card of the member's for this server in these chats. Everything that the
    /// decision changes belongs in the same transaction.
    pub async fn decide(
        &self,
        call: &Call,
        tx: &Transaction,
        threads: &[String],
    ) -> Result<Decided, Error> {
        lock_assignments(tx, &call.actor).await?;
        lock_servers(tx, &call.actor, &[self.server.to_owned()]).await?;
        // Giving a bot a server in the settings is no answer to one card, and connects them all.
        let in_settings = self.connects && self.thread.is_none() && self.message.is_none();
        let change = self.change(match in_settings {
            true => Which::Unconnected,
            false => Which::Open,
        });
        let mut outcome = Outcome::default();
        let answered = match self.message {
            Some(message) => Some(self.card(call, tx, (threads, message)).await?),
            None => None,
        };
        match answered.filter(|card| !Which::Open.takes(card)) {
            // Answering it once more changes nothing, even where other copies are open.
            Some(card) => outcome.note(&card),
            None => outcome = change.make(call, tx, threads).await?,
        }
        let is_new = in_settings || outcome.changed > 0 || outcome.connected;
        if !is_new && !outcome.dismissed && outcome.waits_for_others {
            return Err(not_yours());
        }
        Ok(Decided {
            events: outcome.events,
            assigns: is_new || !outcome.dismissed,
            resolved: outcome.changed > 0,
        })
    }
}

/// A server that a bot lost.
pub struct Lost<'a> {
    pub bot: &'a str,
    pub server: &'a str,
}

/// Opens the cards again that said these servers are connected.
pub async fn reopen(call: &Call, tx: &Transaction, lost: &[Lost<'_>]) -> Result<Vec<Told>, Error> {
    let mut found = Vec::with_capacity(lost.len());
    let mut held = Vec::new();
    for Lost { bot, server } in lost {
        let change = Change {
            bot,
            server,
            which: Which::Connected,
            status: "pending",
            message: None,
        };
        let threads = threads_of(tx, &call.actor, bot, Some(server)).await?;
        if lost.len() == 1 {
            return Ok(change.make(call, tx, &threads).await?.events);
        }
        let mut cards = Vec::new();
        for threads in threads.chunks(AT_ONCE) {
            let mut after = None;
            loop {
                let mut others = Outcome::default();
                let asked = (threads, after);
                let (found, next) = change.page(call, tx, asked, &mut others).await?;
                cards.extend(found);
                if next.is_none() {
                    break;
                }
                after = next;
            }
        }
        held.extend(cards.iter().map(|card| card.thread.clone()));
        found.push((change, cards));
    }
    // Two servers can be in the same chats, so all of them are taken first and in their order.
    hold_threads(tx, &held).await?;
    let mut outcome = Outcome::default();
    for (change, mut cards) in found {
        while !cards.is_empty() {
            let rest = cards.split_off(cards.len().min(AT_ONCE));
            change.apply(call, tx, cards, &mut outcome).await?;
            cards = rest;
        }
    }
    Ok(outcome.events)
}
