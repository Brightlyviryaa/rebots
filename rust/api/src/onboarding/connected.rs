//! What follows once someone connected an app from a chat. Mirrors `markAppConnected` in
//! `apps/api/src/account/onboarding.ts`.

use std::collections::{HashMap, HashSet};

use rakazo_contract::value::Value;
use rakazo_db::columns::Columns;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;
use tokio::time::Instant;

use super::LISTING;
use super::opened;
use crate::integrations::apps::{PRESETS, called, connected};
use crate::integrations::connected_prompt;
use crate::integrations::connections::Id;
use crate::integrations::connections::catalog::of_provider;
use crate::integrations::permits::allow_signed_in;
use crate::integrations::presets::{endpoint, preset};
use crate::integrations::servers::app_card::{changed, give, target};
use crate::integrations::servers::cards::{lock_assignments, lock_servers};
use crate::integrations::servers::probe::tool_name;
use crate::organizations::item_in;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::runs::{self, Queued};
use crate::threads::blocks::kind;
use crate::threads::messages::Reader;
use crate::threads::target::{Chat, Target};
use crate::threads::write::Row;
use crate::threads::{Event, append, assert_visible, hold, locking};

/// Work that goes on is recorded once for each card.
const NONCE: &str = "app-connected:";

/// The run a card came from, when it is the member's own in this chat.
struct Origin {
    bot: String,
    /// Whether it goes on by itself: someone asked for it, and it did not fail.
    goes_on: bool,
    /// The member's message it began with.
    source: Option<String>,
}

/// A card's message.
struct Card {
    bot: Option<String>,
    run: Option<String>,
    origin: Option<Origin>,
}

/// A tool server that the member just signed in to from a card.
pub struct SignedIn<'a> {
    pub id: &'a str,
    pub revision: i32,
    pub name: &'a str,
    pub slug: &'a str,
    pub endpoint: Option<&'a str>,
}

struct Connected {
    slug: String,
    name: String,
    /// The organization's connection, when it was that one.
    shared: Option<String>,
}

/// What was connected, unless nothing is.
async fn found(
    call: &Call,
    input: &Value,
    signed_in: Option<&SignedIn<'_>>,
) -> Result<Option<Connected>, Error> {
    let provider = given(input, "provider");
    let connector = input.at("connectorId").as_str().unwrap_or(Id::USUAL.name());
    if connector == PRESETS {
        let Some(preset) = preset(provider) else {
            return Ok(None);
        };
        let connected = |name: &str| Connected {
            slug: preset.id.clone(),
            name: name.to_owned(),
            shared: None,
        };
        if let Some(signed_in) = signed_in {
            let own = preset.url.as_deref();
            let is_same = own.is_some() && endpoint(own) == endpoint(signed_in.endpoint);
            let connected = is_same.then(|| connected(signed_in.name));
            return Ok(Some(connected.ok_or_else(changed)?));
        }
        let is_connected = preset.is_connected(call).await?;
        return Ok(is_connected.then(|| connected(&preset.name)));
    }
    let Some(id) = Id::of(connector) else {
        return Ok(None);
    };
    // Its provider says what is connected.
    let apps = of_provider(call, id, provider, Instant::now() + LISTING).await?;
    let app = called(&apps, provider, |app| (&app.slug, &app.name));
    let slug = app.map_or(provider, |app| &app.slug);
    let connected = |shared| Connected {
        slug: slug.to_owned(),
        name: app.map_or(provider, |app| &app.name).to_owned(),
        shared,
    };
    let asked = input.at("organizationConnectionId").as_str();
    let Some(asked) = asked.filter(|id| !id.is_empty()) else {
        let is_connected = app.is_some_and(|app| app.connected);
        return Ok(is_connected.then(|| connected(None)));
    };
    let sql = format!(
        r#"SELECT item."id" FROM "connections" AS item WHERE item."id" = $3 AND item."connectorId" = $4
            AND lower(item."provider") = lower($5) AND item."status" = 'connected' AND {}"#,
        item_in("item", "$1", "$2")
    );
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let params: [&dyn Param; 5] = [space, user, &asked, &connector, &slug];
    let row = call.db.first(&sql, &params).await?;
    let shared: Option<String> = row.map(|row| row.try_get(0)).transpose()?;
    Ok(shared.map(|shared| connected(Some(shared))))
}

/// The group chat a card is in, and its bots.
async fn group_of(call: &Call, thread: &str, bot: &str) -> Result<(String, Vec<String>), Error> {
    let sql = r#"SELECT "groupId" FROM "threads" WHERE "id" = $1 AND "spaceId" = $2"#;
    let row = call.db.first(sql, &[&thread, &call.actor.space_id]).await?;
    let group: Option<String> = row.ok_or(Error::Missing)?.try_get(0)?;
    let group = group.filter(|id| !id.is_empty()).ok_or(Error::Missing)?;
    let asked = [("groupId", group.as_str())];
    let asked: Value = rakazo_contract::value::Object::from_iter(asked).into();
    let Target { thread, chat } = Target::get(call, &asked).await?;
    let Chat::Group { members, .. } = chat else {
        return Err(Error::Missing);
    };
    let bots: Vec<String> = members.into_iter().map(|member| member.bot).collect();
    if !bots.iter().any(|member| member == bot) {
        return Err(Error::Missing);
    }
    Ok((thread, bots))
}

/// Refuses a card that another tab gave another account meanwhile.
fn assert_asks(blocks: &[Value], input: &Value, server: &str) -> Result<(), Error> {
    let asks = |block: &&Value| {
        kind(block) == Some("app_connect")
            && ["provider", "connectorId"]
                .iter()
                .all(|name| block.at(name) == input.at(name))
    };
    let card = blocks.iter().find(asks).ok_or_else(changed)?;
    match target(card) {
        Some(other) if other != server => Err(changed()),
        _ => Ok(()),
    }
}

/// Marks the app's cards in the chat, and has the bots that waited for it go on. A card on which
/// the member signed in to a server is the only one marked, and its bot gets the server.
pub async fn mark(
    call: &Call,
    input: &Value,
    signed_in: Option<&SignedIn<'_>>,
) -> Result<(), Error> {
    let thread = input.at("threadId").as_str().filter(|id| !id.is_empty());
    if let Some(thread) = thread {
        assert_visible(call, thread).await?;
    }
    let (bot, own) = opened(call, input).await?;
    let (thread, bots) = match thread.filter(|thread| *thread != own) {
        Some(thread) => group_of(call, thread, &bot).await?,
        None => (own, vec![bot.clone()]),
    };
    let Some(app) = found(call, input, signed_in).await? else {
        return Ok(());
    };
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let message = input.at("messageId").as_str().unwrap_or_default();
    let connector = input.at("connectorId").as_str();

    let tx = call.db.begin(locking()).await?;
    if let Some(SignedIn { id, .. }) = signed_in {
        // In the order in which the settings and a removal take them.
        allow_signed_in(&tx, &call.actor, &call.caller, id).await?;
        lock_assignments(&tx, &call.actor).await?;
        lock_servers(&tx, &call.actor, &[(*id).to_owned()]).await?;
    }
    // Two apps can be connected at the same time from one message.
    hold(&tx, &thread).await?;
    // The first cards open a chat, and later ones are near its end.
    let sql = r#"WITH near AS (
            SELECT "id", "botId", "runId", "blocks" @> '[{"kind": "app_connect"}]' AS "asks" FROM "messages"
            WHERE "threadId" = $1 AND ("id" = $2 OR NOT $6 AND (
                "id" IN (SELECT "id" FROM "messages" WHERE "threadId" = $1 ORDER BY "seq", "id" LIMIT 100)
                OR "id" IN (SELECT "id" FROM "messages" WHERE "threadId" = $1 ORDER BY "seq" DESC, "id" DESC LIMIT 200)))
        )
        SELECT card."id", card."botId", card."runId", run."botId",
            run."trigger" IN ('user', 'follow_up') AND run."status" NOT IN ('cancelled', 'failed'), source."id"
        FROM near AS card
        LEFT JOIN "runs" AS run ON run."id" = card."runId" AND run."spaceId" = $4 AND run."userId" = $5
            AND run."botId" = ANY($3) AND run."threadId" = $1
            AND EXISTS (SELECT 1 FROM near WHERE near."runId" = run."id" AND near."botId" = ANY($3))
            AND EXISTS (SELECT 1 FROM "bots" WHERE "id" = run."botId" AND "archivedAt" IS NULL)
        LEFT JOIN "messages" AS source ON source."id" = run."sourceMessageId" AND source."role" = 'user'
            AND source."authorUserId" = $5 AND source."threadId" = $1
        WHERE card."asks""#;
    let alone = signed_in.is_some();
    let params: [&dyn Param; 6] = [&thread, &message, &bots, space, user, &alone];
    let mut cards = HashMap::new();
    for row in tx.rows(sql, &params).await? {
        let origin = row.try_get::<_, Option<String>>(3)?;
        let origin = origin.map(|bot| {
            Ok::<_, Error>(Origin {
                bot,
                goes_on: row.try_get(4)?,
                source: row.try_get(5)?,
            })
        });
        let card = Card {
            bot: row.try_get(1)?,
            run: row.try_get(2)?,
            origin: origin.transpose()?,
        };
        cards.insert(row.try_get::<_, String>(0)?, card);
    }

    let reader = Reader::of(call, &thread);
    let ids: Vec<String> = cards.keys().cloned().collect();
    let rows = Row::all(
        &tx,
        &reader,
        r#"m."id" = ANY($2) ORDER BY m."seq" DESC"#,
        &[&ids],
    )
    .await?;
    let marks = |block: &Value| {
        let of_account = ["accountParentId", "accountServerId"]
            .iter()
            .any(|name| block.at(name).is_truthy());
        let shared = block.at("organizationConnectionId");
        let is_meant = match &app.shared {
            Some(id) => shared.as_str() == Some(id),
            None => shared.is_undefined(),
        };
        if (of_account && signed_in.is_none()) || !is_meant {
            return None;
        }
        connected(block, connector, &app.slug)
    };
    if let Some(SignedIn { id, .. }) = signed_in {
        let row = rows.iter().find(|row| row.id == message);
        let row = row.ok_or_else(changed)?;
        let is_own = cards.get(&row.id).is_some_and(|card| {
            let runs = card.origin.as_ref().is_some_and(|run| run.bot == bot);
            card.bot.as_ref() == Some(&bot) && (card.run.is_none() || runs)
        });
        if !is_own {
            return Err(changed());
        }
        assert_asks(&row.blocks(&reader).all, input, id)?;
    }
    let mut changes = Vec::new();
    for row in rows {
        let Some(card) = cards.remove(&row.id) else {
            continue;
        };
        let asking = card.bot.unwrap_or_else(|| bot.clone());
        let is_own =
            card.run.is_none() || card.origin.as_ref().is_some_and(|run| run.bot == asking);
        if bots.contains(&asking)
            && is_own
            && row.blocks(&reader).all.iter().any(|b| marks(b).is_some())
        {
            changes.push((row, asking, card.origin));
        }
    }
    // The other bots of a group go on only once the card it was connected from is known.
    let confirmed = changes
        .iter()
        .any(|(row, asking, origin)| row.id == message && *asking == bot && origin.is_some());
    let (mut told, mut seqs, mut next) = (HashSet::new(), Vec::new(), Vec::new());
    for (row, asking, origin) in changes {
        if asking != bot && !confirmed {
            continue;
        }
        if let Some(SignedIn { id, revision, .. }) = signed_in {
            give(call, &tx, &bot, id, *revision).await?;
        }
        if let Some(origin) = origin
            && told.insert(asking.clone())
            && confirmed
            && origin.goes_on
        {
            let work = Queued {
                bot: &asking,
                thread: &thread,
                user,
                trigger: "follow_up",
            };
            let prefix = signed_in.map(|signed_in| tool_name(signed_in.slug, ""));
            let prompt = connected_prompt::app(&app.name, prefix.as_deref());
            let task = work.task(call, &tx, prompt, &Columns::default()).await?;
            let mut more = Columns::default();
            more.set("clientNonce", format!("{NONCE}{}", row.id));
            more.set_given("sourceMessageId", origin.source);
            next.push(work.run(call, &tx, &task, &more).await?);
        }
        let id = row.id.clone();
        let Some(blocks) = row.change(&tx, &reader, |_, block| marks(block)).await? else {
            continue;
        };
        let kind = "thread.message.updated";
        let event = Event::of_message((space, &thread, &asking), kind, (&id, blocks));
        seqs.push(append(&call.services.db, &tx, event).await?);
    }
    tx.commit().await?;
    for seq in seqs {
        call.services.signals.thread_changed(&thread, seq);
    }
    for run in &next {
        runs::wake(call, run).await;
    }
    Ok(())
}
