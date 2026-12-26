//! What a connected app can do, for whoever sets which of it needs approval. Mirrors
//! `connections.tools` in `apps/api/src/routes/connections.ts`.

use indexmap::IndexMap;
use rakazo_connectors::{Connection, Tool};
use rakazo_contract::value::{Object, Value};
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::owner::Owner;
use super::{COLUMNS, Id, Saved, usable};
use crate::integrations::servers::address::network;
use crate::models::outside::Asker;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;

fn shown(tool: Tool) -> Value {
    let shown: Object = [
        ("name", Value::from(tool.name)),
        ("description", tool.description.into()),
        (
            "readOnly",
            tool.only_reads.map_or(Value::Undefined, Value::from),
        ),
        ("approvalKey", tool.key.into()),
    ]
    .into_iter()
    .collect();
    shown.into()
}

pub async fn tools(call: &Call, input: &Value) -> Result<Value, Error> {
    let none = || Ok(Vec::<Value>::new().into());
    let (connector, app) = (given(input, "connectorId"), given(input, "provider"));
    let Some(id) = Id::of(connector) else {
        return none();
    };
    let sql = format!(
        r#"SELECT {COLUMNS} FROM "connections" AS item
        WHERE {} AND item."connectorId" = $3 AND lower(item."provider") = lower($4)
            AND item."status" = 'connected'
        ORDER BY item."createdAt", item."id""#,
        usable()
    );
    let actor = &call.actor;
    let params: [&dyn Param; 4] = [&actor.space_id, &actor.user_id, &connector, &app];
    let rows = call.db.rows(&sql, &params).await?;
    let rows = rows
        .iter()
        .map(Saved::read)
        .collect::<Result<Vec<_>, _>>()?;
    if rows.is_empty() {
        return none();
    }
    let services = &call.services;
    let prepared = services.apps.providers.prepare(services, &call.db, id);
    let Some(provider) = prepared.await?.provider else {
        return none();
    };
    let connections = rows.into_iter().map(|row| Connection {
        id: row.id,
        app: row.app,
        account: row.account,
        organization: row.organization,
    });
    let mut connections: Vec<_> = connections.collect();
    // The member's own come first.
    connections.sort_by_key(|connection| connection.organization.is_some());
    let context = Owner::new(actor, None).context(None);
    let network = network(&Asker::of(call));
    let found = provider
        .tools(&context, app, &connections, &network)
        .await?;
    let mut tools: IndexMap<String, Tool> = IndexMap::new();
    for tool in found.into_iter().filter(|tool| !tool.is_batch) {
        let known = tools.entry(tool.key.to_lowercase());
        let does_write = tool.only_reads == Some(false);
        let known = known.or_insert(tool);
        if does_write {
            known.only_reads = Some(false);
        }
    }
    Ok(tools.into_values().map(shown).collect::<Vec<_>>().into())
}
