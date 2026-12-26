//! `messaging/*`: the chat apps in which a member writes to their bots. Mirrors
//! `apps/api/src/routes/messaging.ts`.

mod deployment;

use std::collections::HashSet;

use indexmap::IndexSet;
use rakazo_contract::value::{Object, Value};
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::{given, ok};
use crate::messaging::identities::{self, Bot, Identity, across};
use crate::messaging::slack::Slack;
use crate::messaging::{Connected, Messaging, channels, connections, forms, lines, workspaces};
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};

const OWN: [(&str, Handler); 19] = procedures![
    "messaging/channels/leave" => leave_channel,
    "messaging/channels/list" => list_channels,
    "messaging/channels/respond" => answer_channel,
    "messaging/connections/list" => list_connections,
    "messaging/connections/respond" => answer_connection,
    "messaging/connections/revoke" => revoke_connection,
    "messaging/identities/setBot" => set_identity_bot,
    "messaging/identities/unlink" => unlink,
    "messaging/installations/complete" => complete_workspace,
    "messaging/installations/list" => list_workspaces,
    "messaging/installations/remove" => remove_workspace,
    "messaging/installations/setBot" => set_workspace_bot,
    "messaging/installations/start" => start_workspace,
    "messaging/link/start" => start_link,
    "messaging/personal/list" => list_lines,
    "messaging/personal/prepare" => prepare_line,
    "messaging/personal/remove" => remove_line,
    "messaging/personal/save" => save_line,
    "messaging/status" => status,
];

pub fn all() -> impl Iterator<Item = (&'static str, Handler)> {
    OWN.into_iter().chain(deployment::PROCEDURES)
}

/// For what makes no sense as this server is set up.
fn unavailable() -> Error {
    Refused::new("BAD_REQUEST", 400, "Bad Request").into()
}

fn slack(call: &Call) -> Result<&Slack, Error> {
    let slack = call.services.messaging.slack.as_ref();
    slack.ok_or_else(unavailable)
}

async fn list_workspaces(call: Call, _: Value) -> Result<Value, Error> {
    if call.services.messaging.slack.is_some() {
        return workspaces::list(&call).await;
    }
    Ok(Object::from_iter([
        ("available", Value::from(false)),
        ("installations", Vec::<Value>::new().into()),
        ("personalLinkAvailable", false.into()),
    ])
    .into())
}

async fn start_workspace(call: Call, input: Value) -> Result<Value, Error> {
    let bot = input.at("botId").as_str();
    let url = workspaces::start(&call, slack(&call)?, bot).await?;
    Ok(Object::from_iter([("url", url)]).into())
}

async fn complete_workspace(call: Call, input: Value) -> Result<Value, Error> {
    let (state, code) = (given(&input, "state"), given(&input, "code"));
    workspaces::complete(&call, slack(&call)?, state, code).await?;
    Ok(ok())
}

async fn remove_workspace(call: Call, input: Value) -> Result<Value, Error> {
    slack(&call)?;
    workspaces::remove(&call, given(&input, "id")).await?;
    Ok(ok())
}

async fn set_workspace_bot(call: Call, input: Value) -> Result<Value, Error> {
    slack(&call)?;
    workspaces::set_bot(&call, given(&input, "id"), given(&input, "botId")).await?;
    Ok(ok())
}

/// The member's bots that answer a room of a chat app in this Space, and in which.
async fn channel_bots(
    call: &Call,
    messaging: &Messaging,
    connected: &Connected,
) -> Result<Vec<Value>, Error> {
    let db = across(call);
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let own = messaging.workspaces();
    let mut bots = IndexSet::new();
    // Only a bot's creator starts its routines from a chat, so only they learn that it answers.
    if let Some(bot) = &messaging.channel_bot {
        let sql =
            r#"SELECT 1 FROM "bots" WHERE "id" = $1 AND "userId" = $2 AND "archivedAt" IS NULL"#;
        if db.first(sql, &[bot, user]).await?.is_some() {
            let carried = connected.providers.iter().filter(|provider| {
                let is_carried = matches!(provider.as_str(), "slack" | "teamchat-emulator");
                is_carried && Some(provider.as_str()) != own
            });
            bots.extend(carried.map(|provider| (bot.clone(), provider.clone())));
        }
    }
    // A workspace that was disconnected keeps its rooms, but nobody answers in them any more.
    let sql = r#"SELECT DISTINCT room."botId", room."provider" FROM "external_conversations" AS room
        JOIN "bots" AS bot ON bot."id" = room."botId" AND bot."userId" = $2 AND bot."archivedAt" IS NULL
        WHERE room."spaceId" = $1 AND room."provider" = ANY($3) AND ($4::text IS NULL OR room."provider" <> $4
            OR EXISTS (SELECT 1 FROM "messaging_installations" AS place
                WHERE place."spaceId" = $1 AND place."provider" = $4 AND place."workspaceId" = room."workspaceId"
                    AND starts_with(room."externalKey", place."id" || ':')))
        ORDER BY 1, 2"#;
    let params: [&dyn Param; 4] = [space, user, &connected.providers, &own];
    for row in db.rows(sql, &params).await? {
        bots.insert((row.try_get(0)?, row.try_get(1)?));
    }
    let shown = bots
        .into_iter()
        .map(|(bot, provider)| Object::from_iter([("botId", bot), ("provider", provider)]).into());
    Ok(shown.collect())
}

/// The names of the apps that an administrator could still set up.
fn missing_apps(messaging: &Messaging, connected: &Connected) -> Vec<String> {
    let lines = [forms::LINQ, forms::LINQ_WHATSAPP];
    let lines = lines.iter().filter(|_| messaging.has_settings).copied();
    let known = connected.providers.iter().map(String::as_str);
    let known = known.chain(messaging.workspaces()).chain(lines);
    let known: HashSet<String> = known.map(crate::messaging::name).collect();
    let all: IndexSet<String> = forms::all()
        .filter(|_| messaging.has_settings)
        .map(crate::messaging::name)
        .collect();
    all.into_iter()
        .filter(|name| !known.contains(name))
        .collect()
}

fn shown_bot(bot: &Bot) -> Value {
    Object::from_iter([
        ("id", bot.id.as_str()),
        ("name", bot.name.as_str()),
        ("spaceId", bot.space.as_str()),
        ("spaceName", bot.space_name.as_str()),
    ])
    .into()
}

async fn status(call: Call, input: Value) -> Result<Value, Error> {
    let messaging = &call.services.messaging;
    let identities = identities::list(&call).await?;
    let bots = if input.at("includeLinkableBots").is_truthy() {
        Some(identities::linkable_bots(&call).await?)
    } else {
        None
    };
    let connected = messaging.connected(&call).await?;
    let channel_bots = channel_bots(&call, messaging, &connected).await?;
    let can_manage = messaging.has_settings && deployment::can_manage(&call).await?;
    let is_enabled = !connected.providers.is_empty() || messaging.has_settings || can_manage;
    let missing = missing_apps(messaging, &connected);
    let addresses = messaging.addresses(&call, &connected).await;
    let shown = identities.iter().map(|identity| {
        let mut shown = identity.shown();
        // WhatsApp lets a line only answer.
        if messaging.has_settings && identity.provider == forms::LINQ_WHATSAPP {
            shown.insert("replyOnly", true);
        }
        Value::from(shown)
    });
    let shown: Vec<Value> = shown.collect();
    let mut status = Object::from_iter([
        ("enabled", Value::from(is_enabled)),
        ("providers", connected.providers.into()),
        ("addresses", addresses.into()),
        ("openSignup", messaging.open_signup.into()),
        ("identities", shown.into()),
    ]);
    if messaging.has_settings {
        status.insert("personalLinqAvailable", true);
    }
    if can_manage {
        status.insert("canManageDeployment", true);
    }
    if !missing.is_empty() {
        status.insert("setupApps", missing);
    }
    if let Some(bots) = bots {
        let is_linked = |bot: &&Bot| {
            let mut linked = identities.iter();
            linked.any(|identity: &Identity| identity.bot_id == bot.id)
        };
        let free: Vec<Value> = bots
            .iter()
            .filter(|bot| !is_linked(bot))
            .map(shown_bot)
            .collect();
        status.insert("linkableBots", free);
        // Only a bot of their own can answer for a workspace they connect.
        let mut bots = bots.iter();
        let has_own = bots.any(|bot| bot.is_own && bot.space == call.actor.space_id);
        status.insert("hasWorkspaceBot", has_own);
    }
    if !channel_bots.is_empty() {
        status.insert("channelBots", channel_bots);
    }
    if let Some(own) = messaging.workspaces() {
        status.insert("workspaceProviders", vec![Value::from(own)]);
    }
    Ok(status.into())
}

async fn start_link(call: Call, input: Value) -> Result<Value, Error> {
    identities::start_link(&call, given(&input, "botId")).await
}

async fn set_identity_bot(call: Call, input: Value) -> Result<Value, Error> {
    identities::set_bot(&call, given(&input, "identityId"), given(&input, "botId")).await
}

async fn unlink(call: Call, input: Value) -> Result<Value, Error> {
    identities::unlink(&call, given(&input, "identityId")).await?;
    Ok(ok())
}

async fn list_channels(call: Call, _: Value) -> Result<Value, Error> {
    Ok(channels::list(&call).await?.into())
}

async fn answer_channel(call: Call, input: Value) -> Result<Value, Error> {
    let accept = input.at("accept").is_truthy();
    channels::respond(&call, given(&input, "membershipId"), accept).await
}

async fn leave_channel(call: Call, input: Value) -> Result<Value, Error> {
    channels::leave(&call, given(&input, "membershipId")).await?;
    Ok(ok())
}

async fn list_connections(call: Call, _: Value) -> Result<Value, Error> {
    Ok(connections::list(&call).await?.into())
}

async fn answer_connection(call: Call, input: Value) -> Result<Value, Error> {
    if input.at("accept").is_truthy() {
        // The person who asked is told in their chat app.
        return Err(Error::Elsewhere);
    }
    connections::decline(&call, given(&input, "connectionId")).await
}

async fn revoke_connection(call: Call, input: Value) -> Result<Value, Error> {
    connections::revoke(&call, given(&input, "connectionId")).await?;
    Ok(ok())
}

/// Where members can connect lines of their own.
fn own_lines(call: &Call) -> Result<&Messaging, Error> {
    let messaging = &call.services.messaging;
    if !messaging.has_settings {
        return Err(unavailable());
    }
    Ok(messaging)
}

async fn list_lines(call: Call, _: Value) -> Result<Value, Error> {
    let messaging = &call.services.messaging;
    let lines = match messaging.has_settings {
        true => lines::list(&call, messaging).await?,
        false => Vec::new(),
    };
    Ok(Object::from_iter([
        ("available", Value::from(messaging.has_settings)),
        ("connections", lines.into()),
    ])
    .into())
}

async fn prepare_line(call: Call, input: Value) -> Result<Value, Error> {
    lines::prepare(own_lines(&call)?, given(&input, "provider"))
}

async fn save_line(call: Call, input: Value) -> Result<Value, Error> {
    lines::save(&call, own_lines(&call)?, &input).await
}

async fn remove_line(call: Call, input: Value) -> Result<Value, Error> {
    own_lines(&call)?;
    lines::remove(&call, given(&input, "id")).await?;
    Ok(ok())
}
