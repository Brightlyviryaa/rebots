//! Sign-ins to tool servers. Mirrors `beginMcpOAuth` and the `mcp.oauth` procedures in
//! `apps/api/src/routes/mcp.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use url::Url;

use super::app_card::{self, Came, Card, check_now, finish};
use super::assignments::approve;
use super::broker::begin::{self as broker, Begun, Unbegun};
use super::broker::complete::complete as finish_sign_in;
use super::broker::disconnect as end_sign_in;
use super::cards::Answer;
use super::create::tell_changed;
use super::health::Seen;
use super::probe::{PENDING, begin_signed_in};
use super::sign_in::{SignIn, Status};
use super::{CLIENT_REQUIRED, NO_REGISTRATION, Server};
use crate::integrations::permits;
use crate::organizations::{admin_required, managed};
use crate::routes::{given, ok};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// What whoever began the sign-in hears.
pub fn told(unbegun: Unbegun) -> Error {
    match unbegun {
        Unbegun::NeedsClient { .. } => {
            let error = ClientError::new(Kind::BadRequest, NO_REGISTRATION);
            error.with_code(CLIENT_REQUIRED).into()
        }
        Unbegun::Other(error) => error,
    }
}

/// What a sign-in that began is to whoever began it.
pub fn shown(begun: &Begun) -> Value {
    let status = |status: &str| Object::from_iter([("status", status)]);
    match begun {
        Begun::Connected => status("already_connected"),
        Begun::NotAsked => status("authorization_not_requested"),
        Begun::Waits { session, address } => {
            let mut shown = status("authorization_required");
            shown.insert("sessionId", session.as_str());
            shown.insert("authorizationUrl", address.as_str());
            shown
        }
    }
    .into()
}

/// Begins to sign in. `input` holds what the member's app sends for it, and `bot` gets the server
/// once the member did.
pub async fn begin(
    call: &Call,
    input: &Value,
    (id, expected): (&str, Option<&str>),
    bot: Option<&str>,
    keeps_card: bool,
) -> Result<Begun, Unbegun> {
    let (db, actor) = (&call.db, &call.actor);
    let page = call.services.site.page("/mcp/oauth/callback");
    // Apps leave the address out, as only the web's own is ever used.
    let redirect = input.at("redirectUri").as_str().filter(|it| !it.is_empty());
    if redirect.is_some_and(|it| Url::parse(it).map(String::from).ok().as_ref() != Some(&page)) {
        let message = "The sign-in address does not match this server's configuration.";
        let error = ClientError::new(Kind::BadRequest, message);
        return Err(error.with_code("MCP_OAUTH_REDIRECT_MISMATCH").into());
    }
    let server = Server::here(db, actor, id).await?;
    if let Some(server) = &server {
        permits::assert_server(db, actor, &server.permit()).await?;
    }
    let card = input.at("card");
    let of_app = Card::read(card).filter(|card| card.app.is_some());
    if let Some(card) = &of_app {
        let address = server
            .as_ref()
            .and_then(|server| server.endpoint.as_deref());
        check_now(call, card, Some(id), address).await?;
    }
    // Only admins sign in to the organization's server. A member uses it as it is.
    if let Some(server) = server.filter(|server| server.organization.is_some())
        && managed(db, actor).await? != server.organization
    {
        return match SignIn::of_server(call, &server).await?.status {
            Status::Connected => Ok(Begun::Connected),
            // Nobody asked the server, so that this answers no app's card.
            Status::Unused if of_app.is_none() => Ok(Begun::NotAsked),
            _ => Err(admin_required().into()),
        };
    }
    let asked = broker::Asked {
        server: id,
        expected,
        app: input.at("client").as_str(),
        redirect: &page,
        captures_loopback: input.at("capturesLoopback").is_truthy(),
        bot,
        card: match keeps_card {
            true => card.as_object().map(|_| card.clone().into()),
            false => None,
        },
    };
    let begun = Box::pin(broker::begin(call, asked)).await;
    if let Err(Unbegun::NeedsClient { revision, .. }) = &begun {
        let seen = Seen::failed(NO_REGISTRATION, None);
        seen.record(call, id, *revision).await;
    }
    begun
}

/// How the member came to be signed in, unless they are only about to be.
pub fn came(begun: &Begun) -> Option<Came> {
    match begun {
        Begun::Connected => Some(Came::Before),
        Begun::NotAsked => Some(Came::Unasked),
        Begun::Waits { .. } => None,
    }
}

/// Gives a bot the server, as a member does who answers its card.
pub async fn give(call: &Call, bot: &str, server: &str) -> Result<(), Error> {
    let asked = Object::from_iter([("botId", bot), ("serverId", server)]);
    approve(call, &asked.into()).await?;
    Ok(())
}

/// `mcp/oauth/begin`.
pub async fn asked(call: &Call, input: &Value) -> Result<Value, Error> {
    let id = given(input, "serverId");
    let card = Card::read(input.at("card"));
    if let Some(card) = card.as_ref().filter(|card| card.app.is_none()) {
        let answer = Answer {
            bot: &card.bot,
            server: id,
            thread: Some(&card.thread),
            message: Some(&card.message),
            connects: true,
        };
        answer.check(call).await?;
    }
    let bot = input.at("botId").as_str().filter(|_| card.is_none());
    let of_app = card.filter(|card| card.app.is_some());
    let is_exact = input.at("client").as_str() == Some("exact");
    let expected = input.at("expectedEndpoint").as_str();
    let keeps_card = of_app.is_some() || is_exact;
    let begun = begin(call, input, (id, expected), bot, keeps_card).await;
    let begun = begun.map_err(told)?;
    // A sign-in on its way keeps the bot itself, and answers later.
    match (&of_app, came(&begun)) {
        (Some(card), Some(came)) if finish(call, id, card, &came).await? => {
            return Ok(shown(&Begun::Connected));
        }
        (None, Some(Came::Before)) => {
            if let Some(bot) = bot {
                give(call, bot, id).await?;
            }
        }
        _ => {}
    }
    Ok(shown(&begun))
}

/// `mcp/oauth/complete`.
pub async fn complete(call: &Call, input: &Value) -> Result<Value, Error> {
    let [session, state, code] = ["sessionId", "state", "code"].map(|name| given(input, name));
    let done = Box::pin(finish_sign_in(call, session, state, code)).await?;
    let (id, revision) = (done.server.as_str(), done.revision);
    let card = done.card.map(Value::from);
    let of_app = card.as_ref().and_then(Card::read);
    let of_app = of_app.filter(|card| card.app.is_some());
    let mut card_error = None;
    // A card that is gone gives no bot the server. After any other failure the member finds the
    // server connected, and can approve once more.
    if let Some(card) = of_app {
        card_error = match finish(call, id, &card, &Came::Now(revision)).await {
            Ok(_) => None,
            Err(error) if matches!(error, Error::Missing) || app_card::is_changed(&error) => {
                Some(app_card::GONE)
            }
            Err(error) => return Err(error),
        };
    } else {
        let bot = || {
            done.bot
                .map(|bot| Object::from_iter([("botId", bot)]).into())
        };
        if let Some(Value::Object(mut asked)) = card.or_else(bot) {
            asked.insert("serverId", id);
            match approve(call, &asked.into()).await {
                Ok(_) | Err(Error::Missing) => {}
                Err(error) => return Err(error),
            }
        }
    }
    // What was seen before the sign-in is over, unless the server was changed since.
    Seen::unknown(None, None).record(call, id, revision).await;
    tell_changed(call, None);
    begin_signed_in(call, id, revision);
    let mut answer = Object::from_iter([("ok", true)]);
    if let Some(error) = card_error {
        answer.insert("cardError", error);
    }
    Ok(answer.into())
}

/// `mcp/oauth/disconnect`.
pub async fn disconnect(call: &Call, id: &str) -> Result<Value, Error> {
    let server = Server::here(&call.db, &call.actor, id).await?;
    if let Some(server) = server.filter(|server| server.organization.is_some())
        && managed(&call.db, &call.actor).await? != server.organization
    {
        return Err(admin_required().into());
    }
    if let Some(revision) = end_sign_in(call, id).await? {
        let seen = Seen::unknown(Some(PENDING), None);
        seen.record(call, id, revision).await;
    }
    Ok(ok())
}
