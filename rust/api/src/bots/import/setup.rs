//! Tells which steps of an import's checklist are done. Mirrors
//! `apps/api/src/bots/agent-import-setup.ts`.

use std::collections::{HashMap, HashSet};

use futures_util::{StreamExt, TryStreamExt, stream};
use indexmap::IndexSet;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{parse_json, trim};
use rakazo_db::query::Queries;
use rakazo_db::value::Param;
use serde_json::{Map, Value as Json};

use crate::integrations::servers::sign_in::secret_in;
use crate::models::Connections;
use crate::models::catalog::canonical;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::stored::StoredShape;

const RECORD: StoredShape<'static> = StoredShape {
    table: "agent_imports",
    name: "created",
    shape: "import/record",
};
const AT_ONCE: usize = 8;

fn listed(input: &Value, name: &str) -> Vec<String> {
    let list = input.at(name).as_array().unwrap_or_default();
    list.iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The names of what a server was found to need. A record of an older release has none.
fn names<'a>(need: &'a Value, kind: &str) -> Option<Vec<&'a str>> {
    let names = need.at(kind).as_array()?;
    Some(names.iter().filter_map(Value::as_str).collect())
}

/// The values of one kind. Nothing when they are kept in another way than this one.
fn values(material: &Map<String, Json>, kind: &str) -> Option<HashMap<String, String>> {
    let Some(values) = material.get(kind) else {
        return Some(HashMap::new());
    };
    let values = values.as_object()?.iter();
    values
        .map(|(name, value)| Some((name.clone(), value.as_str()?.to_owned())))
        .collect()
}

/// Whether every value is there that the server needs.
async fn is_complete(
    call: &Call,
    server: &str,
    secret: Option<&str>,
    (credentials, env): (Vec<&str>, Vec<&str>),
) -> Result<bool, Error> {
    if credentials.is_empty() && env.is_empty() {
        return Ok(true);
    }
    let Some(secret) = secret.filter(|secret| !secret.is_empty()) else {
        return Ok(false);
    };
    let sql = format!(
        r#"SELECT secret."ciphertext" FROM "secrets" AS secret WHERE secret."id" = $3 AND {}"#,
        secret_in("secret")
    );
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let Some(row) = call.db.first(&sql, &[space, user, &secret]).await? else {
        return Ok(false);
    };
    let opened = call.services.sealer.open(row.try_get(0)?, secret).await;
    // What is wrong with it can quote the secret, so it is not logged.
    let material: Option<Json> = opened.ok().and_then(|text| parse_json(&text).ok());
    let Some(material) = material else {
        let message = "imported mcp server credential could not be read";
        let fields = [("mcp.server.id", server.into())];
        call.services.log.warn(message, &fields);
        return Ok(false);
    };
    let kept = material
        .as_object()
        .and_then(|material| Some((values(material, "headers")?, values(material, "env")?)));
    let Some((headers, variables)) = kept else {
        return Ok(false);
    };
    let has = |kept: &HashMap<String, String>, names: &[&str]| {
        let mut names = names.iter();
        names.all(|name| kept.get(*name).is_some_and(|value| !trim(value).is_empty()))
    };
    Ok(has(&headers, &credentials) && has(&variables, &env))
}

/// Allowing a server is not enough: each value it was found to need must be there too.
async fn server_state(
    call: &Call,
    id: String,
    secret: Option<Option<String>>,
    need: Option<&Value>,
    is_given: bool,
) -> Result<(String, Value), Error> {
    let need = need.filter(|_| secret.is_some());
    let needed = need.and_then(|need| Some((names(need, "credentials")?, names(need, "env")?)));
    let state = match (need, needed) {
        (Some(need), Some(_)) if need.at("unverifiable").is_truthy() => "unverifiable".into(),
        (Some(_), Some(needed)) if is_given => {
            let secret = secret.flatten();
            let complete = is_complete(call, &id, secret.as_deref(), needed).await?;
            complete.into()
        }
        _ => Value::from(false),
    };
    Ok((id, state))
}

pub async fn state(call: &Call, input: &Value) -> Result<Value, Error> {
    let bot = given(input, "botId");
    let (space, user) = (&call.actor.space_id, &call.actor.user_id);
    let (servers, routines) = (listed(input, "serverIds"), listed(input, "routineIds"));
    let owned = r#"SELECT "id", "secretId" FROM "mcp_servers"
        WHERE "spaceId" = $1 AND "userId" = $2 AND "id" = ANY($3)"#;
    let assigned = r#"SELECT "serverId" FROM "bot_mcp_servers"
        WHERE "spaceId" = $1 AND "userId" = $2 AND "botId" = $3 AND "serverId" = ANY($4)"#;
    let active = r#"SELECT routine."id" FROM "routines" AS routine
        JOIN "bots" AS bot ON bot."id" = routine."botId" AND bot."spaceId" = $1 AND bot."userId" = $2
        WHERE routine."botId" = $3 AND routine."id" = ANY($4) AND routine."active""#;
    let imports = r#"SELECT "id", "created" FROM "agent_imports"
        WHERE "spaceId" = $1 AND "userId" = $2 AND "botId" = $3"#;
    let of_servers: [&dyn Param; 3] = [space, user, &servers];
    let of_bot: [&dyn Param; 3] = [space, user, &bot];
    let servers_of_bot: [&dyn Param; 4] = [space, user, &bot, &servers];
    let routines_of_bot: [&dyn Param; 4] = [space, user, &bot, &routines];
    let (owned, assigned, active, imports) = tokio::try_join!(
        call.db.rows(owned, &of_servers),
        call.db.rows(assigned, &servers_of_bot),
        call.db.rows(active, &routines_of_bot),
        call.db.rows(imports, &of_bot),
    )?;
    let mut secrets: HashMap<String, Option<String>> = HashMap::new();
    for row in &owned {
        secrets.insert(row.try_get(0)?, row.try_get(1)?);
    }
    let first = |rows: &[rakazo_db::Row]| {
        let ids = rows.iter().map(|row| row.try_get(0));
        ids.collect::<Result<HashSet<String>, _>>()
    };
    let (assigned, active) = (first(&assigned)?, first(&active)?);
    let mut needs: HashMap<String, Value> = HashMap::new();
    for row in &imports {
        let created: Json = row.try_get(1)?;
        let Some(record) = RECORD.read(&call.services, &created.into()) else {
            // Only the servers of that import are taken for not set up.
            let message = "An import's checklist cannot be read; its setup is not judged";
            RECORD.report(&call.services, row.try_get(0)?, message);
            continue;
        };
        for server in record.at("mcpServers").as_array().unwrap_or_default() {
            needs.insert(given(server, "id").to_owned(), server.clone());
        }
    }
    let servers: IndexSet<String> = servers.into_iter().collect();
    let mut checks = Vec::with_capacity(servers.len());
    for id in servers {
        let (secret, need) = (secrets.remove(&id), needs.get(&id));
        let is_given = assigned.contains(&id);
        checks.push(server_state(call, id, secret, need, is_given));
    }
    let states: Vec<(String, Value)> = stream::iter(checks).buffered(AT_ONCE).try_collect().await?;
    let connected = Connections::new(call, &call.db).providers().await?;
    let providers = listed(input, "providers").into_iter().map(|provider| {
        let is_connected = connected.iter().any(|own| own == canonical(&provider));
        (provider, Value::from(is_connected))
    });
    let routines = routines.into_iter().map(|id| {
        let is_active = active.contains(&id);
        (id, Value::from(is_active))
    });
    let state = Object::from_iter([
        ("providers", Value::from(providers.collect::<Object>())),
        ("serverIds", states.into_iter().collect::<Object>().into()),
        ("routineIds", routines.collect::<Object>().into()),
    ]);
    Ok(state.into())
}
