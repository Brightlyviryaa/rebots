//! Cards on which a member connects an app that is a tool server. Mirrors `checkAppAccount`,
//! `bindAccountToCard` and `finishAppOAuth` in `apps/api/src/routes/mcp-server-accounts.ts`, and
//! `ensureAppServerAccess` in `apps/api/src/integrations/assign-mcp-server.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::Param;

use super::assignments::assign;
use super::sign_in::{SignIn, Status};
use super::{Server, server_in};
use crate::integrations::apps::PRESETS;
use crate::integrations::permits;
use crate::integrations::presets::{endpoint, preset};
use crate::onboarding::connected::{SignedIn, mark};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::threads::blocks::kind;
use crate::threads::messages::Reader;
use crate::threads::write::Row;
use crate::threads::{Event, append, assert_visible, hold, is_visible, locking};

/// The card as the member's app names it.
pub struct Card {
    pub bot: String,
    pub thread: String,
    pub message: String,
    /// The preset it connects; nothing is a card that asks for a server.
    pub app: Option<String>,
}

impl Card {
    pub fn read(card: &Value) -> Option<Self> {
        card.as_object()?;
        Some(Self {
            bot: given(card, "botId").to_owned(),
            thread: given(card, "threadId").to_owned(),
            message: given(card, "messageId").to_owned(),
            app: card.at("appProvider").as_str().map(str::to_owned),
        })
    }
}

const CHANGED: &str = "This account or connection card changed. Ask for a new connection card.";
/// For a member who signed in all the same.
pub const GONE: &str = "Signed in, but the chat card is no longer available for this account. Ask for a new connection card.";

/// The card no longer is what the member saw.
pub fn changed() -> Error {
    ClientError::new(Kind::Conflict, CHANGED).into()
}

pub fn is_changed(error: &Error) -> bool {
    matches!(error, Error::Client(error) if error.message == CHANGED)
}

/// A message with cards, which nobody changes before the transaction ends.
struct Message {
    row: Row,
    bot: String,
}

impl Message {
    /// One of a bot's, from a run that the member started.
    async fn read(
        call: &Call,
        tx: &Transaction,
        reader: &Reader<'_>,
        message: &str,
    ) -> Result<Self, Error> {
        if !is_visible(tx, &call.actor, reader.thread).await? {
            return Err(Error::Missing);
        }
        hold(tx, reader.thread).await?;
        let sql = r#"SELECT m."seq", m."blocks", m."botId" FROM "messages" AS m
            WHERE m."id" = $1 AND m."threadId" = $2 AND m."role" = 'bot' AND EXISTS (
                SELECT 1 FROM "runs" WHERE "id" = m."runId" AND "threadId" = $2 AND "botId" = m."botId"
                    AND "userId" = $3 AND "spaceId" = $4)"#;
        let (thread, viewer, space) = (reader.thread, reader.viewer, reader.space);
        let params: [&dyn Param; 4] = [&message, &thread, &viewer, &space];
        let row = tx.first(sql, &params).await?.ok_or_else(changed)?;
        let (seq, blocks) = (row.try_get(0)?, row.try_get(1)?);
        Ok(Self {
            row: Row::open(reader, message.to_owned(), seq, blocks).await?,
            bot: row.try_get(2)?,
        })
    }
}

/// The server that a card's account is, or else the one that an account is to be added to.
pub fn target(card: &Value) -> Option<&str> {
    let own = card.at("accountServerId").as_str();
    own.or_else(|| card.at("accountParentId").as_str())
}

/// The address of the app on a card.
fn url(card: &Value) -> Option<&'static str> {
    let is_preset = card.at("connectorId").as_str() == Some(PRESETS);
    let app = preset(given(card, "provider")).filter(|_| is_preset)?;
    app.url.as_deref()
}

/// Refuses a card that is not open for this server at this address.
pub async fn check(
    call: &Call,
    tx: &Transaction,
    card: &Card,
    server: Option<&str>,
    address: Option<&str>,
) -> Result<(), Error> {
    let reader = Reader::of(call, &card.thread);
    let message = Message::read(call, tx, &reader, &card.message).await?;
    let blocks = message.row.blocks(&reader).all;
    let block = blocks.iter().find(|block| {
        kind(block) == Some("app_connect")
            && block.at("connectorId").as_str() == Some(PRESETS)
            && block.at("provider").as_str() == card.app.as_deref()
    });
    let block = block.filter(|block| block.at("status").as_str() == Some("pending"));
    let block = block.ok_or_else(changed)?;
    let app = url(block);
    let app = app.filter(|app| endpoint(Some(app)) == endpoint(address));
    let is_other = target(block).is_some_and(|target| server != Some(target));
    if message.bot != card.bot || is_other || app.is_none() {
        return Err(changed());
    }
    Ok(())
}

/// The same, on its own.
pub async fn check_now(
    call: &Call,
    card: &Card,
    server: Option<&str>,
    address: Option<&str>,
) -> Result<(), Error> {
    let tx = call.db.begin(locking()).await?;
    check(call, &tx, card, server, address).await?;
    Ok(tx.commit().await?)
}

/// Keeps on a card which account was added from it, before the member signs in to that. A card
/// that was left meanwhile goes on with the same account.
pub async fn bind(
    call: &Call,
    tx: &Transaction,
    (thread, message): (&str, &str),
    parent: &Server,
    account: &str,
) -> Result<i32, Error> {
    let reader = Reader::of(call, thread);
    let Message { row, bot } = Message::read(call, tx, &reader, message).await?;
    let is_of = |block: &Value| {
        kind(block) == Some("app_connect")
            && block.at("accountParentId").as_str() == Some(&parent.id)
    };
    let blocks = row.blocks(&reader).all;
    let card = blocks
        .iter()
        .find(|block| is_of(block))
        .ok_or_else(changed)?;
    let app = url(card);
    let address = parent.endpoint.as_deref();
    let address = address.filter(|address| parent.enabled && !address.is_empty());
    if address.is_none() || endpoint(app) != endpoint(address) {
        return Err(changed());
    }
    // Only an account that was removed gets another in its place, so that a second click adds none.
    if let Some(earlier) = card.at("accountServerId").as_str() {
        let sql = r#"SELECT 1 FROM "mcp_servers" WHERE "id" = $1"#;
        if tx.first(sql, &[&earlier]).await?.is_some() {
            return Err(changed());
        }
    }
    let changes = row.change(tx, &reader, |_, block| {
        let is_open = is_of(block) && block.at("status").as_str() == Some("pending");
        let mut card = block.as_object().filter(|_| is_open)?.clone();
        card.insert("accountServerId", account);
        Some(card.into())
    });
    let blocks = changes.await?.ok_or_else(changed)?;
    let chat = (reader.space, thread, bot.as_str());
    let event = Event::of_message(chat, "thread.message.updated", (message, blocks));
    append(&call.services.db, tx, event).await
}

/// How the member came to be signed in.
pub enum Came {
    /// With a sign-in that made this revision.
    Now(i32),
    Before,
    /// The server asked for no sign-in.
    Unasked,
}

/// Marks the card of an app that the member signed in to, and has the bot go on. Answers no where
/// nothing shows that the server is theirs.
pub async fn finish(call: &Call, id: &str, card: &Card, came: &Came) -> Result<bool, Error> {
    let app = card.app.as_deref().ok_or(Error::Missing)?;
    assert_visible(call, &card.thread).await?;
    let server = Server::here(&call.db, &call.actor, id).await?;
    let server = server.filter(|server| match came {
        Came::Now(revision) => server.enabled && server.revision == *revision,
        _ => server.enabled,
    });
    let server = server.ok_or_else(changed)?;
    let sign_in = SignIn::of_server(call, &server).await?;
    if matches!(came, Came::Unasked) {
        if !sign_in.bearer && !sign_in.headers {
            return Ok(false);
        }
    } else if sign_in.status != Status::Connected {
        let message = "Sign in to this account before continuing.";
        return Err(ClientError::new(Kind::Conflict, message).into());
    }
    let chat = Object::from_iter([
        ("botId", card.bot.as_str()),
        ("threadId", &card.thread),
        ("messageId", &card.message),
        ("connectorId", PRESETS),
        ("provider", app),
    ]);
    let signed_in = SignedIn {
        id: &server.id,
        revision: server.revision,
        name: &server.name,
        slug: &server.slug,
        endpoint: server.endpoint.as_deref(),
    };
    mark(call, &chat.into(), Some(&signed_in)).await?;
    Ok(true)
}

/// Lets the bot use a server that is still as it was when the member signed in to it.
pub async fn give(
    call: &Call,
    tx: &Transaction,
    bot: &str,
    server: &str,
    revision: i32,
) -> Result<(), Error> {
    let actor = &call.actor;
    let sql = format!(
        r#"SELECT item."installId", item."organizationId" IS NOT NULL, item."allBots" OR EXISTS (
                SELECT 1 FROM "bot_mcp_servers" WHERE "serverId" = item."id" AND "botId" = $5
                    AND "userId" = $2 AND "spaceId" = $1)
            FROM "mcp_servers" AS item
            WHERE item."id" = $3 AND item."revision" = $4 AND item."enabled" AND {}"#,
        server_in("item")
    );
    let params: [&dyn Param; 5] = [&actor.space_id, &actor.user_id, &server, &revision, &bot];
    let row = tx.first(&sql, &params).await?.ok_or_else(changed)?;
    let permit = permits::Server {
        id: server.to_owned(),
        install: row.try_get(0)?,
        is_shared: row.try_get(1)?,
    };
    permits::assert_server(tx, actor, &permit).await?;
    if !row.try_get::<_, bool>(2)? {
        assign(call, tx, bot, server).await?;
    }
    Ok(())
}
