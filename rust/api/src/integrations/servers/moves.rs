//! Moves a server's further accounts with it, as all of them sign in at its address. Mirrors
//! `prepareMoves`, `lockServerAndMoves` and `applyMoves` in
//! `apps/api/src/routes/mcp-server-accounts.ts`.

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use rakazo_mcp::oauth::material::{Fields, Material, is_given, object};
use rakazo_mcp::settings::{Client, Reached, Settings, Update};
use serde_json::Value as Json;

use super::create::{names, spelled};
use super::kept::{Owner, Sealed, hold_credentials};
use super::sign_in::SignIn;
use super::{Server, probe};
use crate::auth::session::Actor;
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::is_paused;
use crate::spaces::policy::tool_key;

/// Accounts can be kept to Spaces that the member is not in right now.
const REASON: &str = "move every account of an MCP server to its new address";

/// The accounts of the server `$1`, which are always the member `$2`'s own.
const ACCOUNTS: &str =
    r#"item."accountOfId" = $1 AND item."userId" = $2 AND item."organizationId" IS NULL"#;

/// What was typed for an account was meant for the address it had then.
pub fn address_changed() -> Error {
    let message = "This server's address changed. Reopen the account and try again.";
    ClientError::new(Kind::Conflict, message).into()
}

/// An account keeps the address of its server: a form that was opened before the server moved
/// still sends the old one, which is no attempt to change it.
pub fn at_server(existing: &Server, settings: &mut Settings) -> Result<(), Error> {
    let own = existing.endpoint.as_ref();
    let own = own.filter(|own| existing.account_of.is_some() && !own.is_empty());
    let transport = settings.transport();
    let has_client = matches!(settings.client, Client::Given(_));
    let has_secret = settings.secret.as_ref().is_some_and(|it| !it.is_empty());
    let (
        Some(own),
        Reached::At {
            events,
            endpoint,
            headers,
        },
    ) = (own, &mut settings.reached)
    else {
        return Ok(());
    };
    let moved = transport != existing.transport || spelled(endpoint) != spelled(own);
    let has_headers = headers.values().any(|value| is_given(Some(value)));
    if moved && (has_client || has_secret || has_headers) {
        return Err(address_changed());
    }
    *events = existing.transport == "sse";
    endpoint.clone_from(own);
    Ok(())
}

/// An account as it was when its move was prepared, and what it is to have.
pub struct Move {
    id: String,
    revision: i32,
    secret: Option<String>,
    text: Option<String>,
    next: Option<Sealed>,
    clears: bool,
    headers: Json,
}

/// An account as it is stored.
struct Account {
    id: String,
    space: Option<String>,
    is_everywhere: bool,
    revision: i32,
    secret: Option<String>,
    text: Option<String>,
    headers: Json,
}

async fn accounts(db: &impl Queries, server: &str, user: &str) -> Result<Vec<Account>, Error> {
    let sql = format!(
        r#"SELECT item."id", item."spaceId", item."revision", item."secretId", secret."ciphertext", item."headers",
                item."allSpaces" OR EXISTS (SELECT 1 FROM "mcp_server_spaces" WHERE "serverId" = item."id")
            FROM "mcp_servers" AS item LEFT JOIN "secrets" AS secret ON secret."id" = item."secretId"
            WHERE {ACCOUNTS}"#
    );
    let rows = db.rows(&sql, &[&server, &user]).await?;
    let read = rows.iter().map(|row| {
        Ok(Account {
            id: row.try_get(0)?,
            space: row.try_get(1)?,
            revision: row.try_get(2)?,
            secret: row.try_get(3)?,
            text: row.try_get(4)?,
            headers: row.try_get(5)?,
            is_everywhere: row.try_get(6)?,
        })
    });
    read.collect()
}

impl Move {
    async fn of(
        call: &Call,
        account: Account,
        settings: &Settings,
        moves: bool,
    ) -> Result<Self, Error> {
        let stored = match &account.headers {
            Json::Object(headers) => headers.clone(),
            _ => Fields::new(),
        };
        let kept = match (&account.secret, &account.text) {
            (Some(id), Some(text)) => {
                let sealed = Sealed {
                    id: id.clone(),
                    text: text.clone(),
                };
                // One that cannot be opened fails the save, so that a later one can still move it.
                sealed.read(call).await?
            }
            _ => Some(Material::default()),
        };
        let update = match kept {
            // One that was broken before cannot go along.
            None if moves => Update::Store(Material::default()),
            None => Update::Keep,
            Some(kept) => {
                // Sent blank, so that the stored values stay only while the address does.
                let blank = stored.keys().map(|name| (name.clone(), Json::from("")));
                let blank = blank.collect();
                let settings = Settings {
                    reached: match &settings.reached {
                        Reached::At {
                            events, endpoint, ..
                        } => Reached::At {
                            events: *events,
                            endpoint: endpoint.clone(),
                            headers: blank,
                        },
                        with => with.clone(),
                    },
                    secret: None,
                    client: Client::Same,
                    clears: false,
                };
                settings.update(&kept, moves, false)
            }
        };
        let none = Fields::new();
        let (next, clears, headers) = match &update {
            Update::Store(material) => {
                let headers = object(&material.fields, "headers").unwrap_or(&none);
                let next = match *material == Material::default() {
                    true => None,
                    false => Some(Sealed::new(call, material).await?),
                };
                let clears = next.is_none();
                (next, clears, names(headers))
            }
            Update::Keep if moves => (None, false, names(&none)),
            Update::Keep => (None, false, names(&stored)),
        };
        Ok(Self {
            id: account.id,
            revision: account.revision,
            secret: account.secret,
            text: account.text,
            next,
            clears,
            headers,
        })
    }

    fn is_of(&self, account: &Account) -> bool {
        self.id == account.id
            && self.revision == account.revision
            && self.secret == account.secret
            && self.text == account.text
    }

    async fn make(
        &self,
        tx: &Transaction,
        actor: &Actor,
        account: &Account,
        settings: &Settings,
    ) -> Result<(), Error> {
        if let Some(next) = &self.next {
            let home = Actor {
                user_id: actor.user_id.clone(),
                space_id: account.space.clone().unwrap_or(actor.space_id.clone()),
            };
            let is_everywhere = account.is_everywhere || account.space.is_none();
            next.insert(tx, &Owner::member(&home, is_everywhere))
                .await?;
        }
        let changes = self.next.is_some() || self.clears;
        let next = self.next.as_ref().map(|next| next.id.as_str());
        let sql = r#"UPDATE "mcp_servers" SET "transport" = $2, "endpoint" = $3, "headers" = $4,
                "revision" = "revision" + 1, "healthStatus" = 'unknown', "healthMessage" = NULL,
                "healthToolCount" = NULL, "healthCheckedAt" = NULL, "updatedAt" = $5,
                "secretId" = CASE WHEN $6 THEN $7 ELSE "secretId" END
            WHERE "id" = $1"#;
        let params: [&dyn Param; 7] = [
            &self.id,
            &settings.transport(),
            &settings.endpoint(),
            &self.headers,
            &Timestamp::now(),
            &changes,
            &next,
        ];
        tx.execute(sql, &params).await?;
        if let Some(secret) = self.secret.as_ref().filter(|_| changes) {
            let sql = r#"DELETE FROM "secrets" WHERE "id" = $1 AND "userId" = $2 AND "organizationId" IS NULL"#;
            tx.execute(sql, &[secret, &actor.user_id]).await?;
        }
        Ok(())
    }
}

/// How the accounts of a server that is to be reached in another way move along: at another
/// address, their sign-ins, secrets and header values stay behind. Nothing stands for a server
/// that stays.
pub async fn plan(
    call: &Call,
    existing: &Server,
    settings: &Settings,
    changes_address: bool,
) -> Result<Option<Vec<Move>>, Error> {
    let refuse = |message: &str| ClientError::new(Kind::BadRequest, message);
    if !changes_address && settings.transport() == existing.transport {
        return Ok(None);
    }
    if existing.account_of.is_some() {
        let message = "This account uses its server's address. Change it on the server.";
        return Err(refuse(message).into());
    }
    if existing.organization.is_some() {
        return Ok(None);
    }
    let system = call.services.db.system(REASON);
    let accounts = accounts(&system, &existing.id, &call.actor.user_id).await?;
    if !accounts.is_empty() && settings.command().is_some() {
        let message =
            "This MCP server has other accounts. Remove them before running it as a command.";
        return Err(refuse(message).into());
    }
    let mut moves = Vec::with_capacity(accounts.len());
    for account in accounts {
        moves.push(Move::of(call, account, settings, changes_address).await?);
    }
    Ok(Some(moves))
}

/// What allows the server and the accounts that move with it, as a Space allows each on its own.
pub fn keys(existing: &Server, moves: Option<&[Move]>) -> Vec<String> {
    let mut keys = existing.permit().keys();
    for one in moves.unwrap_or_default() {
        keys.push(tool_key("mcp", &one.id));
    }
    keys
}

/// Holds the server and the accounts that move with it, in the order of their ids, which whoever
/// changes several of them takes.
pub async fn hold(
    tx: &Transaction,
    actor: &Actor,
    server: &str,
    moves: Option<&[Move]>,
) -> Result<(), Error> {
    let moves = moves.unwrap_or_default();
    let mut ids: Vec<String> = moves.iter().map(|one| one.id.clone()).collect();
    ids.push(server.to_owned());
    ids.sort();
    for id in &ids {
        hold_credentials(tx, id).await?;
    }
    if moves.is_empty() {
        return Ok(());
    }
    let elevated = tx.elevate(REASON).await?;
    let sql = r#"SELECT "id" FROM "mcp_servers" WHERE "userId" = $1 AND "organizationId" IS NULL
        AND "id" = ANY($2) AND ("id" = $3 OR "accountOfId" = $3) ORDER BY "id" FOR UPDATE"#;
    let params: [&dyn Param; 3] = [&actor.user_id, &ids, &server];
    elevated.rows(sql, &params).await?;
    Ok(elevated.restore().await?)
}

/// Moves the accounts, and answers them. Answers nothing where one changed, was added or was
/// removed since, so that the caller prepares them once more.
pub async fn apply(
    tx: &Transaction,
    actor: &Actor,
    server: &str,
    settings: &Settings,
    moves: Option<&[Move]>,
) -> Result<Option<Vec<Server>>, Error> {
    let Some(moves) = moves else {
        return Ok(Some(Vec::new()));
    };
    let elevated = tx.elevate(REASON).await?;
    let accounts = accounts(&*elevated, server, &actor.user_id).await?;
    let mut planned = Vec::with_capacity(moves.len());
    for one in moves {
        planned.extend(
            accounts
                .iter()
                .find(|account| one.is_of(account))
                .map(|account| (one, account)),
        );
    }
    if planned.len() != moves.len() || accounts.len() != moves.len() {
        return Ok(None);
    }
    for (one, account) in planned {
        one.make(&elevated, actor, account, settings).await?;
    }
    let params: [&dyn Param; 2] = [&server, &actor.user_id];
    let moved = Server::all(&*elevated, ACCOUNTS, &params).await?;
    elevated.restore().await?;
    Ok(Some(moved))
}

/// Asks each account at its new address, in its own Space.
pub async fn check(call: &Call, moved: Vec<Server>) {
    for account in moved {
        let actor = &call.actor;
        let space = account.space.as_ref().unwrap_or(&actor.space_id);
        let own = Call {
            db: call.services.db.tenant(space, &actor.user_id),
            actor: Actor {
                user_id: actor.user_id.clone(),
                space_id: space.clone(),
            },
            ..call.clone()
        };
        let begin = async {
            // Nothing runs in a paused Space.
            if !is_paused(&own.db, &own.actor.space_id).await? {
                let sign_in = SignIn::of_server(&own, &account).await?.into();
                probe::begin(&own, account, &sign_in).await?;
            }
            Ok(())
        };
        let begin = async { begin.await.map_err(Error::into_failure) };
        let label = "probe a moved MCP server account";
        call.services.log.best_effort(label, begin).await;
    }
}
