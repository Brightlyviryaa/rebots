//! Adds a remote server by its address, or finds the one that is there, and begins to sign in to
//! it. Mirrors `connect` in `apps/api/src/routes/mcp.ts` and `connectServer` in
//! `mcp-server-accounts.ts` beside it.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::{prefix, trim};
use rakazo_db::query::Options;
use rakazo_db::value::Param;
use uuid::Uuid;

use super::Server;
use super::accounts::{self, add};
use super::app_card::{Card, changed, check_now, finish};
use super::broker::begin::Unbegun;
use super::create::{Config, New, Place, announce, everywhere, prepare};
use super::oauth::{begin, came, give, shown, told};
use super::sign_in::SignIn;
use crate::integrations::presets::endpoint;
use crate::integrations::{own_server, permits, personal_allowed, server_in};
use crate::organizations::{lock, managed};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// A server for the member to enter a client of their own for, at this authorization server.
fn setup(mut server: Value, issuer: Option<&str>) -> Result<Value, Error> {
    if !is_own(&server) {
        return Err(Error::Missing);
    }
    if let (Some(issuer), Value::Object(server)) = (issuer, &mut server) {
        server.insert("oauthAuthorizationServer", issuer);
    }
    let sign_in = Object::from_iter([("status", "authorization_not_requested")]);
    let answer = Object::from_iter([
        ("server", server),
        ("setupRequired", true.into()),
        ("signIn", sign_in.into()),
    ]);
    Ok(answer.into())
}

fn is_own(server: &Value) -> bool {
    server.at("manageable").is_truthy() && !server.at("organization").is_truthy()
}

async fn view(call: &Call, server: &Server) -> Result<Value, Error> {
    let sign_in = SignIn::of_server(call, server).await?;
    let organization = managed(&call.db, &call.actor).await?;
    let shown = server.shown(call, &sign_in, organization.as_deref());
    Ok(shown.into())
}

/// The account that the member chose on a card, or a new one.
async fn account(call: &Call, account: &Value, card: &Card, address: &str) -> Result<Value, Error> {
    let actor = &call.actor;
    let id = given(account, "id");
    let name = account.at("addName");
    if !name.is_undefined() {
        let asked = accounts::Asked {
            server: id,
            name: name.as_str(),
            headers: Object::new().into(),
            client: Value::Undefined,
            endpoint: Some(address),
            transport: None,
            card: Some((&card.thread, &card.message)),
        };
        return add(call, &asked).await;
    }
    let own = format!(
        r#"item."id" = $3 AND item."enabled" AND {}"#,
        own_server("item")
    );
    let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &id];
    let server = Server::all(&call.db, &own, &params).await?.pop();
    let server = server.filter(|server| {
        let own = server.endpoint.as_deref();
        endpoint(own) == endpoint(Some(address))
    });
    let server = server.ok_or_else(changed)?;
    permits::assert_server(&call.db, actor, &server.permit()).await?;
    view(call, &server).await
}

/// The server that is there already at this address, or a new one.
async fn server(call: &Call, name: &str, address: &str) -> Result<Value, Error> {
    let actor = &call.actor;
    let id = Uuid::new_v4().to_string();
    let entered = Object::from_iter([
        (
            "slug",
            Value::from(format!("integration-{}", prefix(&id, 8))),
        ),
        ("name", trim(name).into()),
        ("description", "".into()),
        ("transport", "streamable_http".into()),
        ("endpoint", trim(address).into()),
        ("enabled", true.into()),
    ]);
    let config = Config::read(&entered.into());
    let sealed = prepare(call, &config.settings).await?;
    let tx = call.db.begin(Options::default()).await?;
    // Who connects to the same address twice at once has one server.
    lock(&tx, &format!("mcp-connect:{}", actor.user_id)).await?;
    // The organization's counts as added. An account never stands for the server that was chosen.
    let usable = format!(
        r#"{} AND item."enabled" AND item."endpoint" IS NOT NULL AND item."accountOfId" IS NULL AND {}
            ORDER BY item."createdAt""#,
        server_in("item"),
        personal_allowed("item")
    );
    let params: [&dyn Param; 2] = [&actor.space_id, &actor.user_id];
    let found = Server::all(&tx, &usable, &params).await?;
    let mut found = found.into_iter();
    let found = found.find(|one| endpoint(one.endpoint.as_deref()) == endpoint(Some(address)));
    let is_new = found.is_none();
    let server = match found {
        Some(server) => server,
        None => {
            let new = New {
                config: &config,
                sealed: sealed.as_ref(),
                place: Place::Member(everywhere(actor)),
                all_bots: true,
                account_of: None,
            };
            new.insert(call, &tx).await?
        }
    };
    permits::allow(&tx, actor, &call.caller, &server.permit().keys()).await?;
    tx.commit().await?;
    match is_new {
        true => announce(call, server).await,
        false => view(call, &server).await,
    }
}

/// `mcp/servers/connect`.
pub async fn connect(call: &Call, input: &Value) -> Result<Value, Error> {
    let (name, address) = (given(input, "name"), given(input, "endpoint"));
    let card = Card::read(input.at("card"));
    let chosen = input.at("account");
    let has_account = chosen.as_object().is_some();
    if let Some(card) = card
        .as_ref()
        .filter(|_| chosen.at("addName").is_undefined())
    {
        check_now(call, card, chosen.at("id").as_str(), Some(address)).await?;
    }
    let server = match (&card, has_account) {
        (Some(card), true) => account(call, chosen, card, address).await?,
        (None, true) => {
            let message = "Choose an account from a connection card.";
            return Err(ClientError::new(Kind::BadRequest, message).into());
        }
        (_, false) => server(call, name, address).await?,
    };
    if chosen.at("editClient").is_truthy() {
        return setup(server, None);
    }
    let id = given(&server, "id").to_owned();
    let bot = input.at("botId").as_str().filter(|_| card.is_none());
    let begun = match begin(call, input, (&id, Some(address)), bot, true).await {
        Err(Unbegun::NeedsClient { server: issuer, .. })
            if input.at("offerSetup").is_truthy() && is_own(&server) =>
        {
            return setup(server, issuer.as_deref());
        }
        begun => begun.map_err(told)?,
    };
    let mut sign_in = shown(&begun);
    if let Some(came) = came(&begun) {
        if let Some(card) = &card {
            if finish(call, &id, card, &came).await? {
                sign_in = Object::from_iter([("status", "already_connected")]).into();
            }
        } else if let Some(bot) = bot {
            give(call, bot, &id).await?;
        }
    }
    Ok(Object::from_iter([("server", server), ("signIn", sign_in)]).into())
}
