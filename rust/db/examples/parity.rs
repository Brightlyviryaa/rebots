//! The Rust side of `parity/compare.mjs`: takes one JSON request per line, answers one per line.
#![allow(
    clippy::indexing_slicing,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rakazo_core::failure::{Failure, Kind};
use rakazo_core::locks::hold;
use rakazo_core::logging::Logger;
use rakazo_db::content::artifact::{Opener, Sealer};
use rakazo_db::content::models::{self, Model, SpaceFrom};
use rakazo_db::content::search::{self, Domain};
use rakazo_db::content::{Content, RowRef, Write, crypto, history_text, outbound_owner};
use rakazo_db::error::Error;
use rakazo_db::lease::{self, Lease};
use rakazo_db::query::{Isolation, Options as TransactionOptions, Queries, Scoped};
use rakazo_db::scope::BypassKey;
use rakazo_db::settings::{Settings, Verify};
use rakazo_db::startup::{RowSecurity, time_zone_warning};
use rakazo_db::value::Param;
use rakazo_db::{Database, Options, text};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_postgres::config::Host;

type Answer = Result<Value, Failure>;

#[derive(Default)]
struct State {
    databases: Mutex<HashMap<String, Database>>,
    leases: Mutex<HashMap<String, Arc<Lease>>>,
}

fn model(table: &str) -> &'static Model {
    let all = [
        &models::MESSAGE,
        &models::EVENT,
        &models::ROUTINE_ITEM,
        &models::NATIVE_CALENDAR_REQUEST,
        &models::MEETING_SESSION,
        &models::PHONE_CALL,
        &models::MEMORY_DOCUMENT,
        &models::MEMORY_REVISION,
        &models::MEMBER_MEMORY_DOCUMENT,
        &models::MEMBER_MEMORY_REVISION,
        &models::MEMORY_SUGGESTION,
        &models::THREAD,
        &models::TASK,
        &models::MESSAGING_OUTBOUND_MESSAGE,
        &models::PAGE_READER_STATE,
        &models::EXTERNAL_MESSAGE,
        &models::COLLECTION_RECORD,
        &models::BOT_EMAIL_MESSAGE,
    ];
    all.into_iter()
        .find(|model| model.source.table == table)
        .expect("a known table")
}

fn log() -> Logger {
    Logger::to_sink("parity", |line| eprintln!("rust log: {line}"))
}

fn string<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn owner(model: &Model, row: &Value) -> String {
    if matches!(model.space, SpaceFrom::Scope(_)) {
        return outbound_owner(
            string(row, "idempotencyKey"),
            string(row, "kind"),
            row["identityId"].as_str(),
            row["threadId"].as_str(),
        );
    }
    string(row, model.source.owner).to_owned()
}

fn params(request: &Value) -> Vec<Box<dyn Param>> {
    let given = request["params"].as_array().cloned().unwrap_or_default();
    given
        .into_iter()
        .map(|value| match value {
            Value::String(text) => Box::new(text) as Box<dyn Param>,
            other => Box::new(other),
        })
        .collect()
}

/// The first column of every row, which the scenarios always select as text.
async fn texts(db: &impl Queries, request: &Value) -> Result<Value, Error> {
    let params = params(request);
    let params: Vec<&dyn Param> = params.iter().map(AsRef::as_ref).collect();
    let rows = db.rows(string(request, "sql"), &params).await?;
    rows.iter()
        .map(|row| Ok(Value::from(row.try_get::<_, Option<String>>(0)?)))
        .collect()
}

fn classified(error: &Error) -> Value {
    json!({
        "code": error.code(),
        "unavailable": error.is_unavailable(),
        "conflict": error.is_conflict(),
        "unique": error.is_unique_violation(),
        "foreign": error.is_foreign_key_violation(),
    })
}

fn told(outcome: Result<Value, Error>) -> Value {
    match outcome {
        Ok(value) => value,
        Err(error) => json!({ "refused": classified(&error) }),
    }
}

async fn transaction(db: &Scoped, request: &Value) -> Result<Value, Error> {
    let budget = request["budget"].as_u64().unwrap_or(5_000);
    let options = TransactionOptions {
        budget: Duration::from_millis(budget),
        isolation: if request["serializable"] == true {
            Isolation::Serializable
        } else {
            Isolation::ReadCommitted
        },
    };
    let transaction = db.begin(options).await?;
    let mut answers = Vec::new();
    for step in request["steps"].as_array().unwrap() {
        if let Some(wait) = step["sleep"].as_u64() {
            tokio::time::sleep(Duration::from_millis(wait)).await;
        } else if step["system"] == true {
            let elevated = transaction.elevate("parity").await?;
            answers.push(texts(&*elevated, step).await?);
            elevated.restore().await?;
        } else {
            answers.push(texts(&transaction, step).await?);
        }
    }
    if request["roll_back"] == true {
        drop(transaction);
    } else {
        transaction.commit().await?;
    }
    Ok(answers.into())
}

async fn seal(db: &Database, request: &Value) -> Answer {
    let model = model(string(request, "table"));
    let mut row = request["row"].as_object().unwrap().clone();
    let own = Value::Object(row.clone());
    let owner = owner(model, &own);
    let at = RowRef {
        id: string(&own, "id"),
        owner: &owner,
        space_id: own["spaceId"].as_str(),
    };
    let given: Vec<_> = model
        .fields
        .iter()
        .filter_map(|field| match row.get(field.column) {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) if field.plain_keys.is_none() => {
                Some((field.column, Content::Text(text.clone())))
            }
            Some(value) => Some((field.column, Content::Json(value.clone()))),
        })
        .collect();
    let write = if request["update"] == true {
        Write::Update
    } else {
        Write::Create
    };
    let stored = db.vault().seal(model, &at, write, &given).await?;
    for ((column, _), value) in given.iter().zip(stored.values) {
        let value = match value {
            Content::Text(text) => text.into(),
            Content::Json(value) => value,
        };
        row.insert((*column).to_owned(), value);
    }
    if let Some(tokens) = stored.search_tokens {
        row.insert("searchTokens".into(), tokens.into());
    }
    Ok(Value::Object(row))
}

async fn open(db: &Database, request: &Value) -> Answer {
    let model = model(string(request, "table"));
    let own = request["row"].clone();
    let mut row: Map<String, Value> = own.as_object().unwrap().clone();
    let owner = owner(model, &own);
    let at = RowRef {
        id: string(&own, "id"),
        owner: &owner,
        space_id: own["spaceId"].as_str(),
    };
    for field in model.fields {
        let opened = match (row.get(field.column).cloned(), field.plain_keys) {
            (Some(Value::String(text)), None) => {
                let vault = db.vault();
                vault
                    .open_text(model, &at, field.column, text)
                    .await?
                    .into()
            }
            (Some(value), Some(_)) => {
                db.vault()
                    .open_json(model, &at, field.column, value)
                    .await?
            }
            _ => continue,
        };
        row.insert(field.column.to_owned(), opened);
    }
    Ok(Value::Object(row))
}

fn letters(from: u32, to: u32) -> String {
    // A line for each character whose neighbourhood is not the plain one, so a difference names it.
    let key = crypto::DataKey::new("key".into(), "space".into(), 1, &[7; 32]).unwrap();
    let mut out = String::new();
    for character in (from..to).filter_map(char::from_u32) {
        let text = format!("a{character}b");
        let terms = search::terms(&text).join("|");
        if terms != "a|b" {
            let han = !search::query(&key, &text, Domain::HanPair).is_empty();
            out.push_str(&format!("{:x} {terms} {han}\n", u32::from(character)));
        }
    }
    out
}

fn from_hex(value: &Value) -> Vec<u8> {
    hex::decode(value.as_str().unwrap()).unwrap()
}

async fn artifact(db: &Database, request: &Value) -> Answer {
    let bytes = from_hex(&request["bytes"]);
    let size = usize::try_from(request["pieces"].as_u64().unwrap()).unwrap();
    let ring = db.vault().ring();
    let mut out;
    if request["open"] == true {
        out = Vec::new();
        let (space, file) = (string(request, "space"), string(request, "file"));
        let mut opener = Opener::new(ring.clone(), space, file);
        for piece in bytes.chunks(size) {
            opener.push(piece, &mut out).await?;
        }
        opener.finish(&mut out)?;
    } else {
        let key = ring.current(string(request, "space")).await?;
        let (mut sealer, head) = Sealer::new(key, string(request, "file"))?;
        out = head;
        for piece in bytes.chunks(size) {
            sealer.push(piece, &mut out)?;
        }
        sealer.finish(&mut out)?;
    }
    Ok(hex::encode(out).into())
}

async fn leases(state: &State, db: &Database, request: &Value) -> Answer {
    let key = string(request, "key");
    let system = db.system("parity");
    let own = || hold(&state.leases).get(key).cloned();
    match string(request, "do") {
        "take" => {
            let ttl = Duration::from_millis(request["ttl"].as_u64().unwrap());
            let taken = Lease::take(&system, &log(), key, ttl, None).await?;
            let fence = taken.fence();
            hold(&state.leases).insert(key.to_owned(), Arc::new(taken));
            Ok(fence.into())
        }
        "release" => {
            let lease = hold(&state.leases).remove(key).unwrap();
            Arc::into_inner(lease).unwrap().release().await;
            Ok(Value::Null)
        }
        "lost" => {
            let lost = own().unwrap();
            let wait = Duration::from_secs(10);
            Ok(tokio::time::timeout(wait, lost.lost()).await.is_ok().into())
        }
        "write" => {
            let transaction = system.begin(TransactionOptions::default()).await?;
            let fence = request["fence"].as_i64().unwrap();
            lease::assert_held(&transaction, key, fence, Duration::ZERO).await?;
            transaction.commit().await?;
            Ok(true.into())
        }
        _ => {
            let held = lease::held(&system, &[key.to_owned()]).await?;
            Ok(held.contains_key(key).into())
        }
    }
}

/// What a connection string and the environment beside it say.
fn connection(request: &Value) -> Answer {
    let env = |name: &str| request["env"][name].as_str().map(str::to_owned);
    let Ok(settings) = Settings::parse(string(request, "url"), &env) else {
        return Ok("refused".into());
    };
    let config = &settings.config;
    let host = match &config.get_hosts()[0] {
        Host::Tcp(name) => name.clone(),
        Host::Unix(path) => path.display().to_string(),
    };
    let tls = settings.tls.map(|tls| {
        json!({
            "trusted": tls.verify != Verify::Nothing,
            "named": tls.verify == Verify::Full,
            "roots": tls.roots,
            "direct": tls.direct,
        })
    });
    Ok(json!({
        "host": host,
        "port": config.get_ports()[0],
        "user": config.get_user(),
        "password": config.get_password().map(String::from_utf8_lossy),
        "database": config.get_dbname(),
        "options": config.get_options(),
        "name": config.get_application_name(),
        "bypass": settings.bypass.reveal(),
        "tls": tls,
    }))
}

async fn answer(state: &State, request: &Value) -> Answer {
    let env = |name: &str| std::env::var(name).ok();
    let database = hold(&state.databases).get(string(request, "db")).cloned();
    match string(request, "op") {
        "connect" => {
            let options = Options {
                pool_size: request["pool"]
                    .as_u64()
                    .and_then(|size| size.try_into().ok()),
                encrypt: request["encrypt"].as_bool(),
                application_name: request["name"].as_str().map(str::to_owned),
                ..Options::default()
            };
            let own = Database::new(string(request, "url"), &env, options, &log())
                .map_err(Failure::new)?;
            hold(&state.databases).insert(string(request, "db").to_owned(), own);
            return Ok(Value::Null);
        }
        "letters" => {
            let at = |key: &str| u32::try_from(request[key].as_u64().unwrap()).unwrap();
            return Ok(letters(at("from"), at("to")).into());
        }
        "search_text" => return Ok(history_text::search_text(&request["blocks"]).into()),
        "stored" => {
            return Ok(match &request["value"] {
                Value::String(own) if request["name"] == true => text::stored_name(own).into(),
                Value::String(own) => text::stored(own).into(),
                value => text::stored_json(value).into_owned(),
            });
        }
        "connection" => return connection(request),
        "bypass" => {
            let key = BypassKey::from_password(string(request, "password"));
            return Ok(key.reveal().into());
        }
        "key_id" => return Ok(crypto::key_id(string(request, "value")).into()),
        _ => {}
    }
    let database = database.expect("an open database");
    let scoped = match request["space"].as_str() {
        Some(space) => database.tenant(space, string(request, "user")),
        None => database.system("parity"),
    };
    match string(request, "op") {
        "rows" => Ok(told(texts(&scoped, request).await)),
        "transaction" => Ok(told(transaction(&scoped, request).await)),
        "seal" => seal(&database, request).await,
        "open" => open(&database, request).await,
        "artifact" => artifact(&database, request).await,
        "lease" => leases(state, &database, request).await,
        "tokens" => {
            let domain = match string(request, "domain") {
                "word" => Domain::Word,
                "prefix" => Domain::Prefix,
                _ => Domain::HanPair,
            };
            let vault = database.vault();
            let query = string(request, "query");
            let tokens = vault.search_tokens(string(request, "space"), query, domain);
            Ok(json!(tokens.await?))
        }
        "rotate" => {
            let key = database
                .vault()
                .ring()
                .rotate(string(request, "space"))
                .await?;
            Ok(key.version.into())
        }
        "unreadable" => Ok(database
            .vault()
            .ring()
            .unreadable_master_keys()
            .await?
            .into()),
        "startup" => {
            let security = RowSecurity::read(&scoped).await?;
            Ok(json!([
                security.role,
                security.exempt,
                security.system_blocked,
                security.warning(),
                time_zone_warning(&scoped).await?,
            ]))
        }
        "close" => {
            database.close();
            Ok(Value::Null)
        }
        other => panic!("unknown request {other}"),
    }
}

#[tokio::main]
async fn main() {
    let state = Arc::new(State::default());
    let output = Arc::new(tokio::sync::Mutex::new(tokio::io::stdout()));
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let (state, output) = (state.clone(), output.clone());
        tokio::spawn(async move {
            let request: Value = rakazo_core::js::parse_json(&line).expect("a request");
            let answer = match answer(&state, &request).await {
                Ok(value) => json!({ "id": request["id"], "value": value }),
                Err(error) => json!({
                    "id": request["id"],
                    "error": { "name": match error.kind {
                        Kind::Named(name) => name,
                        _ => error.name(),
                    }, "message": error.message },
                }),
            };
            let line = format!("{answer}\n");
            let mut output = output.lock().await;
            let _ = output.write_all(line.as_bytes()).await;
            let _ = output.flush().await;
        });
    }
}
