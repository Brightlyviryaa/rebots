//! Tool servers and which bots use them. Mirrors parts of `apps/api/src/routes/mcp.ts` and
//! `mcp-server-accounts.ts` beside it.

use rakazo_contract::value::Value;
use rakazo_db::query::Queries;

use crate::integrations::servers::accounts::{self, Asked};
use crate::integrations::servers::create::{self, Config, Whose};
use crate::integrations::servers::save::{self, Access, once};
use crate::integrations::servers::{
    self, assignments, connect, default_clients, oauth, organization, probe, remove,
};
use crate::routes::{given, ok};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 27] = procedures![
    "mcp/assignments/all" => assigned,
    "mcp/assignments/approve" => approve,
    "mcp/assignments/dismiss" => dismiss,
    "mcp/assignments/list" => assigned_to,
    "mcp/assignments/replace" => replace,
    "mcp/defaultClients/get" => default_clients,
    "mcp/defaultClients/remove" => remove_default_client,
    "mcp/defaultClients/save" => save_default_client,
    "mcp/oauth/begin" => begin,
    "mcp/oauth/complete" => complete,
    "mcp/oauth/disconnect" => disconnect,
    "mcp/oauth/sessionSpace" => session_space,
    "mcp/servers/addAccount" => add_account,
    "mcp/servers/agents" => set_bots,
    "mcp/servers/connect" => connect,
    "mcp/servers/create" => create,
    "mcp/servers/createForBots" => create_for_bots,
    "mcp/servers/createForOrganization" => create_for_organization,
    "mcp/servers/createInSpaces" => create_in_spaces,
    "mcp/servers/list" => list,
    "mcp/servers/organizationTools" => save_tools,
    "mcp/servers/remove" => remove,
    "mcp/servers/save" => save,
    "mcp/servers/spaceAccess" => access,
    "mcp/servers/test" => test,
    "mcp/servers/tools" => tools,
    "mcp/servers/update" => update,
];

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    servers::list(&call).await
}

async fn create(call: Call, input: Value) -> Result<Value, Error> {
    create::create(&call, &Config::read(&input), &Whose::default()).await
}

async fn create_for_organization(call: Call, input: Value) -> Result<Value, Error> {
    let whose = Whose {
        is_shared: true,
        ..Whose::default()
    };
    create::create(&call, &Config::read(&input), &whose).await
}

async fn create_for_bots(call: Call, input: Value) -> Result<Value, Error> {
    let whose = Whose {
        bots: Some(once(input.at("botIds"))),
        ..Whose::default()
    };
    create::create(&call, &Config::read(input.at("config")), &whose).await
}

async fn create_in_spaces(call: Call, input: Value) -> Result<Value, Error> {
    let access = Access::read(input.at("access"));
    let whose = Whose {
        spaces: Some(once(input.at("spaceIds"))),
        bots: (!access.all_bots).then_some(access.bots),
        is_shared: false,
    };
    create::create(&call, &Config::read(input.at("config")), &whose).await
}

async fn connect(call: Call, input: Value) -> Result<Value, Error> {
    connect::connect(&call, &input).await
}

async fn add_account(call: Call, input: Value) -> Result<Value, Error> {
    let card = input.at("card");
    let asked = Asked {
        server: given(&input, "id"),
        name: Some(given(&input, "name")),
        headers: input.at("headers").clone(),
        client: input.at("oauthClient").clone(),
        endpoint: input.at("expectedEndpoint").as_str(),
        transport: input.at("expectedTransport").as_str(),
        card: card
            .as_object()
            .map(|_| (given(card, "threadId"), given(card, "messageId"))),
    };
    accounts::add(&call, &asked).await
}

async fn update(call: Call, input: Value) -> Result<Value, Error> {
    save::save(&call, &save::Asked::read(&input, None)).await
}

async fn save(call: Call, input: Value) -> Result<Value, Error> {
    let access = Access::read(input.at("access"));
    save::save(&call, &save::Asked::read(&input, Some(access))).await
}

async fn test(call: Call, input: Value) -> Result<Value, Error> {
    probe::test(&call, given(&input, "id")).await
}

async fn tools(call: Call, input: Value) -> Result<Value, Error> {
    probe::tools(&call, given(&input, "id")).await
}

async fn begin(call: Call, input: Value) -> Result<Value, Error> {
    oauth::asked(&call, &input).await
}

async fn complete(call: Call, input: Value) -> Result<Value, Error> {
    oauth::complete(&call, &input).await
}

async fn disconnect(call: Call, input: Value) -> Result<Value, Error> {
    oauth::disconnect(&call, given(&input, "serverId")).await
}

async fn access(call: Call, _: Value) -> Result<Value, Error> {
    organization::access(&call).await
}

async fn save_tools(call: Call, input: Value) -> Result<Value, Error> {
    organization::save_tools(&call, &input).await?;
    Ok(ok())
}

async fn remove(call: Call, input: Value) -> Result<Value, Error> {
    remove::remove(&call, given(&input, "id")).await?;
    Ok(ok())
}

async fn set_bots(call: Call, input: Value) -> Result<Value, Error> {
    assignments::set_bots(&call, &input).await
}

async fn assigned(call: Call, _: Value) -> Result<Value, Error> {
    assignments::all(&call).await
}

async fn assigned_to(call: Call, input: Value) -> Result<Value, Error> {
    assignments::list(&call, given(&input, "botId")).await
}

async fn approve(call: Call, input: Value) -> Result<Value, Error> {
    assignments::approve(&call, &input).await
}

async fn dismiss(call: Call, input: Value) -> Result<Value, Error> {
    assignments::dismiss(&call, &input).await?;
    Ok(ok())
}

async fn replace(call: Call, input: Value) -> Result<Value, Error> {
    assignments::replace(&call, &input).await
}

async fn default_clients(call: Call, _: Value) -> Result<Value, Error> {
    default_clients::list(&call).await
}

async fn save_default_client(call: Call, input: Value) -> Result<Value, Error> {
    default_clients::save(&call, &input).await
}

async fn remove_default_client(call: Call, input: Value) -> Result<Value, Error> {
    default_clients::remove(&call, given(&input, "issuer")).await
}

/// The Space in which the member began to sign in to a server, as they may be in another by now.
async fn session_space(call: Call, input: Value) -> Result<Value, Error> {
    let reason = "locate the member's own pending OAuth sign-in across their Spaces";
    let system = call.services.db.system(reason);
    let sql = r#"SELECT began."spaceId" FROM "mcp_oauth_sessions" AS began WHERE began."id" = $1 AND began."userId" = $2
        AND EXISTS (SELECT 1 FROM "space_members" WHERE "spaceId" = began."spaceId" AND "userId" = $2)"#;
    let id = given(&input, "sessionId");
    let row = system.first(sql, &[&id, &call.actor.user_id]).await?;
    let space: Option<String> = row.map(|row| row.try_get(0)).transpose()?;
    Ok(space.into())
}
