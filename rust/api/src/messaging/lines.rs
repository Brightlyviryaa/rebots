//! Linq lines that members connect for their own bots, for texts or for WhatsApp. Mirrors
//! `packages/adapters/src/messaging/personal-linq-installations.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, parse_json};
use rakazo_core::logging::Level;
use rakazo_core::random;
use rakazo_db::query::{Options, Queries};
use rakazo_db::value::{Name, Param, Timestamp};

use super::Messaging;
use super::forms::{Config, LINQ, LINQ_WHATSAPP};
use super::workspaces::{NO_BOT, own_bots};
use crate::routes::given;
use crate::rpc::Call;
use crate::rpc::error::Error;

/// Where bots for everything may write to people in WhatsApp.
const MARKETS: [&str; 3] = ["EEA", "BR", "TR"];

fn refused(message: impl Into<String>) -> Error {
    ClientError::new(Kind::BadRequest, message.into()).into()
}

fn new_id() -> Result<String, Failure> {
    Ok(hex::encode(random::bytes::<16>()?))
}

pub fn prepare(messaging: &Messaging, provider: &str) -> Result<Value, Error> {
    let id = new_id()?;
    let webhook = messaging.own_webhook(provider, &id)?;
    let prepared = [("id", Value::from(id)), ("webhookUrl", webhook.into())];
    Ok(Object::from_iter(prepared).into())
}

struct Line<'a> {
    id: &'a str,
    provider: &'a str,
    number: &'a str,
    bot: &'a str,
    bot_name: &'a str,
    markets: Option<Value>,
}

impl Line<'_> {
    fn shown(self, messaging: &Messaging) -> Result<Value, Error> {
        let webhook = messaging.own_webhook(self.provider, self.id)?;
        let mut shown = Object::from_iter([
            ("id", Value::from(self.id)),
            ("provider", self.provider.into()),
            ("phoneNumber", self.number.into()),
            ("botId", self.bot.into()),
            ("webhookUrl", webhook.into()),
        ]);
        if !self.bot_name.is_empty() {
            shown.insert("botName", self.bot_name);
        }
        if let Some(markets) = self.markets {
            shown.insert("allowedMarkets", markets);
        }
        Ok(shown.into())
    }
}

/// The countries in which a WhatsApp line may write to people, where that can be read.
async fn markets(call: &Call, id: &str, sealed: &str) -> Option<Value> {
    let read = async {
        let opened = call.services.sealer.open(sealed, id).await?;
        let saved: serde_json::Value = parse_json(&opened)?;
        let saved = Value::from(saved);
        let saved = saved.as_object().cloned().unwrap_or_default();
        Config::read(LINQ_WHATSAPP, &saved).map_err(Failure::new)
    };
    match read.await {
        Ok(config) => config.value("allowedMarkets").cloned(),
        Err(failure) => {
            let fields = [
                ("provider", LINQ_WHATSAPP.into()),
                ("installationId", id.into()),
            ];
            let message = "personal Linq installation unreadable";
            let log = &call.services.log;
            log.emit(Level::Warn, message, Some(&failure), &fields);
            None
        }
    }
}

pub async fn list(call: &Call, messaging: &Messaging) -> Result<Vec<Value>, Error> {
    let db = call.services.db.system("list personal Linq installations");
    let sql = r#"SELECT line."id", line."provider", line."workspaceName", line."botId", bot."name", line."ciphertext"
        FROM "messaging_installations" AS line JOIN "bots" AS bot ON bot."id" = line."botId"
        JOIN "spaces" AS space ON space."id" = line."spaceId" AND space."pausedAt" IS NULL AND space."deletingAt" IS NULL
        WHERE line."userId" = $1 AND line."provider" IN ('linq', 'linq-whatsapp') ORDER BY line."createdAt", line."id""#;
    let mut lines = Vec::new();
    for row in db.rows(sql, &[&call.actor.user_id]).await? {
        let (id, provider): (String, String) = (row.try_get(0)?, row.try_get(1)?);
        let (number, bot): (String, String) = (row.try_get(2)?, row.try_get(3)?);
        let (bot_name, sealed): (String, String) = (row.try_get(4)?, row.try_get(5)?);
        let markets = match provider.as_str() {
            LINQ_WHATSAPP => markets(call, &id, &sealed).await,
            _ => None,
        };
        let line = Line {
            id: &id,
            provider: &provider,
            number: &number,
            bot: &bot,
            bot_name: &bot_name,
            markets,
        };
        lines.push(line.shown(messaging)?);
    }
    Ok(lines)
}

/// What was given, checked as the server's own lines are.
fn config(input: &Value, provider: &str) -> Result<Config, Error> {
    let mut asked = Object::new();
    for name in ["provider", "apiKey", "signingSecret", "phoneNumber"] {
        asked.insert(name, input.at(name).clone());
    }
    if provider == LINQ_WHATSAPP {
        let given = input.at("allowedMarkets");
        let usual = || MARKETS.map(Value::from).to_vec().into();
        let markets = if given.is_nullish() {
            usual()
        } else {
            given.clone()
        };
        asked.insert("allowedMarkets", markets);
    }
    Config::read(provider, &asked).map_err(refused)
}

fn is_id(id: &str) -> bool {
    let is_digit = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    id.len() == 32 && id.bytes().all(is_digit)
}

pub async fn save(call: &Call, messaging: &Messaging, input: &Value) -> Result<Value, Error> {
    let provider = given(input, "provider");
    let config = config(input, provider)?;
    let user = &call.actor.user_id;
    let db = call.services.db.system("save personal Linq installation");
    let sql = format!(
        r#"SELECT bot."name", bot."spaceId" FROM "bots" AS bot WHERE bot."id" = $2 AND {}"#,
        own_bots("$1")
    );
    let bot = given(input, "botId");
    let found = db.first(&sql, &[user, &bot]).await?;
    let found = found.ok_or(NO_BOT)?;
    let (bot_name, space): (String, String) = (found.try_get(0)?, found.try_get(1)?);
    let id = match input.at("id").as_str() {
        Some(id) if !id.is_empty() && !is_id(id) => return Err(refused("Invalid installation id")),
        Some(id) => id.to_owned(),
        None => new_id()?,
    };
    let sql = r#"SELECT "userId", "provider", "botId", "spaceId" FROM "messaging_installations" WHERE "id" = $1"#;
    let known = db.first(sql, &[&id]).await?;
    let mut before = None;
    if let Some(known) = known {
        let (owner, of): (String, String) = (known.try_get(0)?, known.try_get(1)?);
        if owner != *user || of != provider {
            return Err(refused("Linq connection cannot be updated"));
        }
        before = Some((
            known.try_get::<_, String>(2)?,
            known.try_get::<_, String>(3)?,
        ));
    }
    let raw = json_text(&Value::from(config.object()));
    let sealed = call.services.sealer.seal(&raw, &id).await?;
    let number = config.address().unwrap_or_default();
    let (name, now) = (Name(number), Timestamp::now());
    if let Some((old_bot, old_space)) = before {
        let tx = db.begin(Options::default()).await?;
        let sql = r#"UPDATE "messaging_installations" SET "workspaceName" = $1, "spaceId" = $2, "botId" = $3,
            "ciphertext" = $4, "updatedAt" = $5 WHERE "id" = $6"#;
        let params: [&dyn Param; 6] = [&name, &space, &bot, &sealed, &now, &id];
        if tx.execute(sql, &params).await? == 0 {
            return Err(Error::Missing);
        }
        if old_bot != bot || old_space != space {
            let sql = r#"UPDATE "messaging_identities" SET "botId" = $1, "spaceId" = $2, "updatedAt" = $3
                WHERE "installationId" = $4 AND "userId" = $5"#;
            let params: [&dyn Param; 5] = [&bot, &space, &now, &id, user];
            tx.execute(sql, &params).await?;
        }
        tx.commit().await?;
    } else {
        let sql = r#"INSERT INTO "messaging_installations" ("id", "provider", "workspaceId", "workspaceName",
                "spaceId", "userId", "botId", "ciphertext", "updatedAt")
            VALUES ($1, $2, $1, $3, $4, $5, $6, $7, $8)"#;
        let params: [&dyn Param; 8] = [&id, &provider, &name, &space, user, &bot, &sealed, &now];
        db.execute(sql, &params).await?;
    }
    let line = Line {
        id: &id,
        provider,
        number,
        bot,
        bot_name: &bot_name,
        markets: config.value("allowedMarkets").cloned(),
    };
    line.shown(messaging)
}

pub async fn remove(call: &Call, id: &str) -> Result<(), Error> {
    let db = call.services.db.system("remove personal Linq installation");
    let tx = db.begin(Options::default()).await?;
    let sql = r#"SELECT 1 FROM "messaging_installations"
        WHERE "id" = $1 AND "userId" = $2 AND "provider" IN ($3, $4) FOR UPDATE"#;
    let params: [&dyn Param; 4] = [&id, &call.actor.user_id, &LINQ, &LINQ_WHATSAPP];
    if tx.first(sql, &params).await?.is_some() {
        let sql = r#"DELETE FROM "messaging_identities" WHERE "installationId" = $1"#;
        tx.execute(sql, &[&id]).await?;
        let sql = r#"DELETE FROM "messaging_installations" WHERE "id" = $1"#;
        tx.execute(sql, &[&id]).await?;
    }
    tx.commit().await?;
    Ok(())
}
