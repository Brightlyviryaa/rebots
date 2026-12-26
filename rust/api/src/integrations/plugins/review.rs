//! Decides on what people proposed for the marketplace. Mirrors `reviewPluginSubmission` in
//! `apps/api/src/integrations/plugin-submissions.ts`.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::columns::Columns;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};
use serde_json::Value as Json;

use super::actions::Actions;
use super::install::{conflict, refused};
use super::{LISTED, listing, load, not_loaded};
use crate::auth::admins::require_admin;
use crate::integrations::servers::address::check;
use crate::integrations::submissions;
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};

fn bad(message: &str) -> Error {
    ClientError::new(Kind::BadRequest, message).into()
}

/// What the list says of a repository, at the commit that was looked at, as the other lists do.
async fn of_repository(call: &Call, address: &str) -> Result<Columns, Error> {
    let loaded = load(call, address, false).await.map_err(|failure| {
        not_loaded(call, &failure);
        bad("Could not preview a supported plugin from this repository")
    })?;
    let plugin = &loaded.plugin;
    for server in &plugin.servers {
        check(call, Some(&server.endpoint)).await?;
    }
    if plugin.skills.is_empty() && plugin.servers.is_empty() {
        return Err(refused("This plugin has no skills or MCP servers"));
    }
    let mut actions = Actions::of(&plugin.skills);
    for server in &plugin.servers {
        if actions.is_full() {
            break;
        }
        let add = actions.add_server(call, &server.endpoint);
        let label = "read public MCP tools for plugin listing";
        call.services.log.best_effort(label, add).await;
    }
    let mut listing = Columns::default();
    listing.set("pinnedSource", loaded.pinned());
    listing.set("hasConnector", !plugin.servers.is_empty());
    let skills = i32::try_from(plugin.skills.len()).unwrap_or(i32::MAX);
    listing.set("skillCount", skills);
    listing.set("actions", Json::from(actions));
    Ok(listing)
}

/// The same of a tool server.
async fn of_server(call: &Call, endpoint: &str, pinned: String) -> Result<Columns, Error> {
    check(call, Some(endpoint)).await?;
    let mut actions = Actions::default();
    let read = actions.add_server(call, endpoint).await;
    read.map_err(|_| bad("This URL did not answer as an MCP server"))?;
    let mut listing = Columns::default();
    listing.set("pinnedSource", pinned);
    listing.set("hasConnector", true);
    listing.set("skillCount", 0);
    listing.set("actions", Json::from(actions));
    Ok(listing)
}

pub async fn review(call: &Call, input: &Value) -> Result<Value, Error> {
    require_admin(call).await?;
    let id = given(input, "id");
    let sql = r#"SELECT "status", "updatedAt", "name", "description", "website", "endpoint", "source"
        FROM "plugin_submissions" WHERE "id" = $1"#;
    let row = call.db.first(sql, &[&id]).await?;
    let missing = || Refused::new("NOT_FOUND", 404, "Submission not found");
    let row = row.ok_or_else(missing)?;
    if row.try_get::<_, &str>(0)? != "pending" {
        return Err(conflict("Already reviewed"));
    }
    let updated: Timestamp = row.try_get(1)?;
    let text = |index| row.try_get::<_, Option<&str>>(index);
    let (endpoint, source) = (text(5)?, text(6)?);
    let is_given = |text: &&str| !text.is_empty();
    let approves = given(input, "decision") == "approve";
    // A claim only changes how its page reads, so there is nothing to look at.
    let mut decision = if let Some(endpoint) = endpoint.filter(is_given).filter(|_| approves) {
        let commit = listing(text(2)?, text(3)?, text(4)?, Some(endpoint));
        of_server(call, endpoint, format!("{LISTED}{id}@{commit}")).await?
    } else if let Some(source) = source.filter(is_given).filter(|_| approves) {
        of_repository(call, source).await?
    } else {
        Columns::default()
    };
    let status = if approves { "approved" } else { "rejected" };
    decision.set("status", status);
    let reason = (!approves).then(|| given(input, "reason").to_owned());
    decision.set("reason", reason);
    let now = Timestamp::now();
    decision.set("reviewedAt", now);
    decision.set("updatedAt", now);
    // Meanwhile another administrator may have decided, or its author sent it again: only what was
    // looked at is decided on, and once.
    let sql = format!(
        r#"UPDATE "plugin_submissions" SET {} WHERE "id" = $1 AND "status" = 'pending' AND "updatedAt" = $2"#,
        decision.assigned(3)
    );
    let mut params: Vec<&dyn Param> = vec![&id, &updated];
    params.extend(decision.params());
    if call.db.execute(&sql, &params).await? == 0 {
        let message = "Changed or already reviewed. Reload to see it.";
        return Err(conflict(message));
    }
    submissions::decided(call, id).await
}
