//! Further accounts of a member's own remote server: the same address, Spaces and bots, with a
//! client, headers and a sign-in of their own. Mirrors `mcpServerAccountRoutes` in
//! `apps/api/src/routes/mcp-server-accounts.ts`.

use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js::{json_text, length, parse_json, prefix, trim};
use rakazo_core::sealed::digest;
use rakazo_db::query::{Options, Queries, Transaction};
use rakazo_db::row_id;
use rakazo_db::value::{Param, Timestamp};
use unicode_normalization::UnicodeNormalization;

use super::Server;
use super::app_card::bind;
use super::create::{Config, New, Place, announce, name_taken, prepare, tell_changed};
use super::kept::hold_credentials;
use super::moves::address_changed;
use super::probe::tool_name;
use crate::approvals::ACTION;
use crate::availability::{Availability, Kind as Named, require_free_name};
use crate::integrations::presets::endpoint;
use crate::integrations::{own_server, permits};
use crate::organizations::{item_in, lock};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::policy::Policy;
use crate::threads::locking;

/// The member's own bots and rules are in all of their Spaces.
const REASON: &str = "copy the member's own bots and tool rules to their new MCP account";
/// The longest short name of an account.
const LONGEST: usize = 63;
/// What a server's name leaves for the account's, with the brackets around that.
const NAME: usize = 117;

/// What a member asks for.
pub struct Asked<'a> {
    /// The server it is to be an account of.
    pub server: &'a str,
    /// How it is called; nothing counts on from the ones that are there.
    pub name: Option<&'a str>,
    pub headers: Value,
    pub client: Value,
    /// The address and transport that the member saw.
    pub endpoint: Option<&'a str>,
    pub transport: Option<&'a str>,
    /// The chat and the message of the card it was asked for on.
    pub card: Option<(&'a str, &'a str)>,
}

fn short_hash(text: &str, length: usize) -> String {
    digest(text).chars().take(length).collect()
}

/// A short name from a name with a Latin letter or digit in it.
fn derived(name: &str) -> String {
    let mut slug = String::new();
    for char in trim(name).to_lowercase().chars() {
        match char {
            'a'..='z' | '0'..='9' | '_' | '-' => slug.push(char),
            // What stands for several others is one sign.
            _ if slug.ends_with('\0') => {}
            _ => slug.push('\0'),
        }
    }
    let slug = slug.replace('\0', "-");
    let slug = slug.trim_start_matches(['_', '-']).trim_end_matches('-');
    slug.to_owned()
}

/// The server's short name, cut to leave room for the account's, so that both are never the same.
/// A cut one keeps a hash of the whole, and an account without a Latin letter or digit has one of
/// its name: the same name is the same account, and refused the second time.
fn slug(server: &str, name: &str) -> String {
    let own = match name.contains(|char: char| char.is_ascii_alphanumeric()) {
        true => derived(name).chars().take(40).collect(),
        false => {
            let name = trim(name).nfkc().collect::<String>().to_lowercase();
            format!("account-{}", short_hash(&name, 10))
        }
    };
    let room = LONGEST.saturating_sub(own.len());
    match length(server) > room {
        true => {
            let start = prefix(server, room.saturating_sub(7));
            format!("{start}-{}-{own}", short_hash(server, 6))
        }
        false => format!("{server}-{own}"),
    }
}

impl Asked<'_> {
    /// The server, if it is the member's own.
    async fn server(&self, call: &Call, db: &impl Queries) -> Result<Server, Error> {
        let own = format!(r#"item."id" = $3 AND {}"#, own_server("item"));
        let actor = &call.actor;
        let params: [&dyn Param; 3] = [&actor.space_id, &actor.user_id, &self.server];
        let server = Server::all(db, &own, &params).await?.pop();
        let server = server.ok_or(Error::Missing)?;
        permits::assert_organization(db, actor, &server.permit()).await?;
        Ok(server)
    }

    fn is_at(&self, server: &Server) -> bool {
        let wanted = |asked: Option<&str>| asked.is_some_and(|asked| !asked.is_empty());
        (!wanted(self.transport) || self.transport == Some(&server.transport))
            && (!wanted(self.endpoint)
                || endpoint(self.endpoint) == endpoint(server.endpoint.as_deref()))
    }

    fn config(&self, server: &Server, name: &str) -> Config {
        let start = prefix(&server.name, NAME.saturating_sub(length(name)));
        let entered = Object::from_iter([
            ("slug", Value::from(slug(&server.slug, name))),
            ("name", format!("{} ({name})", trim(start)).into()),
            ("description", server.description.as_str().into()),
            ("transport", server.transport.as_str().into()),
            ("endpoint", server.endpoint.clone().into()),
            ("verbatimResults", server.verbatim.into()),
            // One of a server that is off stays off until the member turns it on.
            ("enabled", server.enabled.into()),
            ("headers", self.headers.clone()),
            ("oauthClient", self.client.clone()),
        ]);
        Config::read(&entered.into())
    }
}

/// Where the server is, which its accounts are too.
fn placed(server: &Server) -> Availability {
    let home = server.space.as_deref();
    Availability::new(home, server.all_spaces, server.further.clone())
}

/// The first number from two on that no other account here is called.
async fn number(call: &Call, tx: &Transaction, server: &Server) -> Result<String, Error> {
    let actor = &call.actor;
    let sql = format!(
        r#"SELECT item."slug" FROM "mcp_servers" AS item WHERE {} OR {}"#,
        own_server("item"),
        item_in("item", "$1", "$2")
    );
    let rows = tx.rows(&sql, &[&actor.space_id, &actor.user_id]).await?;
    let taken: Vec<&str> = rows
        .iter()
        .map(|row| row.try_get(0))
        .collect::<Result<_, _>>()?;
    let placed = placed(server);
    let mut number: usize = 2;
    loop {
        let name = number.to_string();
        let slug = slug(&server.slug, &name);
        if !taken.contains(&slug.as_str()) {
            // One in another Space of the member's can be in the way too.
            match require_free_name(tx, actor, Named::Server, &slug, "", &placed).await {
                Ok(()) => return Ok(name),
                Err(Error::Client(_)) => {}
                Err(error) => return Err(error),
            }
        }
        number += 1;
    }
}

/// Adds an account to a server, with the bots and the limits of that.
pub async fn add(call: &Call, asked: &Asked<'_>) -> Result<Value, Error> {
    let refuse = |message: &str| Error::from(ClientError::new(Kind::BadRequest, message));
    let server = asked.server(call, &call.db).await?;
    let has_address = server.endpoint.as_ref().is_some_and(|it| !it.is_empty());
    // A plugin's server is removed and placed with the plugin, which knows of no accounts.
    if server.is_local() || !has_address || server.account_of.is_some() || server.install.is_some()
    {
        return Err(refuse("This MCP server cannot have other accounts."));
    }
    // In the server's own Space, so that moving a Space never parts them.
    if server.space.as_ref() != Some(&call.actor.space_id) {
        let message = "Add accounts to this MCP server from the Space it was added in.";
        return Err(refuse(message));
    }
    if !asked.is_at(&server) {
        return Err(address_changed());
    }
    let added = Box::pin(insert(call, asked, &server)).await;
    let (account, seq) = added.map_err(|error| match error.is_unique_violation() {
        true => name_taken(),
        false => error,
    })?;
    tell_changed(call, None);
    if let Some((seq, (thread, _))) = seq.zip(asked.card) {
        call.services.signals.thread_changed(thread, seq);
    }
    announce(call, account).await
}

async fn insert(
    call: &Call,
    asked: &Asked<'_>,
    server: &Server,
) -> Result<(Server, Option<i32>), Error> {
    let actor = &call.actor;
    let config = asked.config(server, asked.name.unwrap_or("2"));
    let sealed = prepare(call, &config.settings).await?;
    let options = match asked.card {
        Some(_) => locking(),
        None => Options::default(),
    };
    let tx = call.db.begin(options).await?;
    // Names, the Space's policy, and then the server, as a policy that is saved and a server that
    // moves take them.
    lock(&tx, &format!("names:mcpServer:{}", actor.user_id)).await?;
    Policy::held(&tx, &actor.space_id).await?;
    hold_credentials(&tx, &server.id).await?;
    let sql = r#"SELECT 1 FROM "mcp_servers" WHERE "id" = $1 FOR UPDATE"#;
    tx.execute(sql, &[&server.id]).await?;
    // Read again, so that what was changed meanwhile about its bots reaches the account.
    let now = asked.server(call, &tx).await?;
    if now.space != server.space
        || now.slug != server.slug
        || now.transport != server.transport
        || now.endpoint != server.endpoint
    {
        return Err(match asked.is_at(&now) {
            true => {
                let message = "This MCP server changed. Try again.";
                ClientError::new(Kind::Conflict, message).into()
            }
            false => address_changed(),
        });
    }
    let name = match asked.name {
        Some(name) => name.to_owned(),
        None => number(call, &tx, &now).await?,
    };
    let new = New {
        config: &asked.config(&now, &name),
        sealed: sealed.as_ref(),
        place: Place::Member(placed(&now)),
        all_bots: now.all_bots,
        account_of: Some(&now.id),
    };
    let account = new.insert(call, &tx).await?;
    // A Space allows servers by their ids, so that this is a new one there.
    permits::allow(&tx, actor, &call.caller, &account.permit().keys()).await?;
    copy(call, &tx, &now, &account).await?;
    let seq = match asked.card {
        Some(card) => Some(bind(call, &tx, card, &now, &account.id).await?),
        None => None,
    };
    tx.commit().await?;
    Ok((account, seq))
}

fn ids(count: usize) -> Result<Vec<String>, Error> {
    let ids = std::iter::repeat_with(row_id::create).take(count);
    Ok(ids.collect::<Result<_, _>>()?)
}

/// Gives the account's tools to the bots that have the server's, with the limits and rules that
/// the member set for those.
async fn copy(
    call: &Call,
    tx: &Transaction,
    server: &Server,
    account: &Server,
) -> Result<(), Error> {
    let user = &call.actor.user_id;
    let elevated = tx.elevate(REASON).await?;
    // Also where all bots have it, as a bot can have limits of its own.
    let sql = r#"SELECT "id" FROM "bot_mcp_servers" WHERE "userId" = $1 AND "serverId" = $2"#;
    let rows = elevated.rows(sql, &[user, &server.id]).await?;
    let had: Vec<String> = rows
        .iter()
        .map(|row| row.try_get(0))
        .collect::<Result<_, _>>()?;
    let sql = r#"INSERT INTO "bot_mcp_servers" ("id", "spaceId", "botId", "allowAllTools", "allowedTools",
            "userId", "serverId", "createdAt", "updatedAt")
        SELECT new."id", had."spaceId", had."botId", had."allowAllTools", had."allowedTools", $3, $4, $5, $5
        FROM unnest($1::text[], $2::text[]) AS new("id", "had")
            JOIN "bot_mcp_servers" AS had ON had."id" = new."had"
        ON CONFLICT DO NOTHING"#;
    let now = Timestamp::now();
    let params: [&dyn Param; 5] = [&ids(had.len())?, &had, user, &account.id, &now];
    elevated.execute(sql, &params).await?;
    for (table, person, has_space) in [
        ("action_approval_rules", "createdByUserId", true),
        ("user_action_approval_rules", "userId", false),
    ] {
        let rules = Rules {
            table,
            person,
            has_space,
        };
        rules.copy(call, &elevated, server, account).await?;
    }
    Ok(elevated.restore().await?)
}

/// One of the places where a member's rules for tools are.
struct Rules {
    table: &'static str,
    person: &'static str,
    has_space: bool,
}

impl Rules {
    /// Copies the stricter ones. To run always was allowed for the server's sign-in and not for
    /// this one.
    async fn copy(
        &self,
        call: &Call,
        tx: &Transaction,
        server: &Server,
        account: &Server,
    ) -> Result<(), Error> {
        let (contract, user) = (&call.services.contract, &call.actor.user_id);
        let Self { table, person, .. } = self;
        let (space, space_column) = match self.has_space {
            true => (r#""spaceId""#, r#", "spaceId""#),
            false => ("''", ""),
        };
        let sql = format!(
            r#"SELECT "effect", "matchKind", "matchValue", {space} FROM "{table}"
            WHERE "{person}" = $1 AND "matchKind" IN ('tool', 'connection_tool') AND "effect" <> 'always_allow'"#
        );
        let (mut effects, mut kinds, mut values, mut spaces) = (vec![], vec![], vec![], vec![]);
        for row in tx.rows(&sql, &[user]).await? {
            let (kind, value): (String, String) = (row.try_get(1)?, row.try_get(2)?);
            let Some(value) = renamed(contract, &kind, &value, server, account) else {
                continue;
            };
            effects.push(row.try_get::<_, String>(0)?);
            kinds.push(kind);
            values.push(value);
            spaces.push(row.try_get::<_, String>(3)?);
        }
        let given = if self.has_space {
            r#", new."space""#
        } else {
            ""
        };
        let sql = format!(
            r#"INSERT INTO "{table}" ("id", "{person}", "effect", "matchKind", "matchValue"{space_column})
                SELECT new."id", $6, new."effect", new."kind", new."value"{given}
                FROM unnest($1::text[], $2::text[], $3::text[], $4::text[], $5::text[])
                    AS new("id", "effect", "kind", "value", "space")
                ON CONFLICT DO NOTHING"#
        );
        let ids = ids(values.len())?;
        let params: [&dyn Param; 6] = [&ids, &effects, &kinds, &values, &spaces, user];
        tx.execute(&sql, &params).await?;
        Ok(())
    }
}

/// What a rule for a tool of the server is for the account's tool of the same name.
fn renamed(
    contract: &Contract,
    kind: &str,
    value: &str,
    server: &Server,
    account: &Server,
) -> Option<String> {
    if kind == "connection_tool" {
        let action = parse_json::<Value>(value.strip_prefix(ACTION)?).ok()?;
        let action = contract.shape("approval/action", &action).ok()?;
        if action.at("connectionId").as_str() != Some(&server.id) {
            return None;
        }
        // Without the revision, which was the server's.
        let action = Object::from_iter([
            ("connectionId", Value::from(account.id.as_str())),
            ("path", action.at("path").clone()),
            ("connectionName", account.name.as_str().into()),
        ]);
        let action = json_text(&serde_json::Value::from(Value::from(action)));
        return Some(format!("{ACTION}{action}"));
    }
    let start = tool_name(&server.slug, "");
    let (own, tool) = value.split_at_checked(start.len())?;
    let is_own = own.eq_ignore_ascii_case(&start);
    is_own.then(|| tool_name(&account.slug, tool))
}
