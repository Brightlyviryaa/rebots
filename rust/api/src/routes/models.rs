//! The models a member connects, and the one this server offers everyone. Mirrors the parts of
//! `apps/api/src/routes/models.ts` that connect nothing.

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_db::query::Queries;
use rakazo_db::value::{Name, Param, Timestamp};

use super::{given, ok};
use crate::auth::admins::require_admin;
use crate::models::access::Mode;
use crate::models::deployment::Settings;
use crate::models::disconnect::{disconnect, preview};
use crate::models::entry::Entry;
use crate::models::offer::{Purpose, for_purpose, offered, with_connections};
use crate::models::roles::{self, Patch, Place, Wanted, signal};
use crate::models::{default, listing, media, probe, role, settings};
use crate::rpc::error::{Error, Refused};
use crate::rpc::{Call, Handler, procedures};
use crate::spaces::overrides::Holder;

pub const PROCEDURES: [(&str, Handler); 18] = procedures![
    "models/backups" => backups,
    "models/credentials" => credentials,
    "models/deployment/get" => deployment,
    "models/disconnect" => end,
    "models/disconnectPreview" => preview_end,
    "models/forRole" => for_role,
    "models/list" => list,
    "models/media" => media_models,
    "models/probeCatalog" => probe_catalog,
    "models/probeOpenAiCompatible" => probe_server,
    "models/rename" => rename,
    "models/replaceFallback" => replace_backup,
    "models/role" => view_role,
    "models/saveModelSettings" => save_settings,
    "models/setBackups" => set_backups,
    "models/setDefault" => set_default,
    "models/setMedia" => set_media,
    "models/setRole" => set_role,
];

async fn credentials(call: Call, _: Value) -> Result<Value, Error> {
    listing::list(&call).await
}

async fn backups(call: Call, _: Value) -> Result<Value, Error> {
    let role = role(&call.db, &call.actor, "main", None).await?;
    let backups = role.backups.into_iter().map(|mut choice| {
        choice.thinking = None;
        choice.shown().into()
    });
    Ok(Value::Array(backups.collect()))
}

async fn rename(call: Call, input: Value) -> Result<Value, Error> {
    let user_id = &call.actor.user_id;
    let sql = r#"UPDATE "user_model_credentials" SET "label" = $3, "updatedAt" = $4
        WHERE "id" = $1 AND "userId" = $2"#;
    let (id, label) = (given(&input, "credentialId"), Name(given(&input, "label")));
    let params: [&dyn Param; 4] = [&id, user_id, &label, &Timestamp::now()];
    if call.db.execute(sql, &params).await? == 0 {
        return Err(ClientError::new(Kind::NotFound, "Connection not found").into());
    }
    signal(&call);
    Ok(ok())
}

async fn preview_end(call: Call, input: Value) -> Result<Value, Error> {
    let (provider, id) = (given(&input, "provider"), given(&input, "credentialId"));
    preview(&call, provider, id).await
}

async fn end(call: Call, input: Value) -> Result<Value, Error> {
    let id = input
        .at("credentialId")
        .as_str()
        .filter(|id| !id.is_empty());
    disconnect(&call, given(&input, "provider"), id).await?;
    Ok(ok())
}

async fn deployment(call: Call, _: Value) -> Result<Value, Error> {
    require_admin(&call).await?;
    let system = call
        .services
        .db
        .system("read the deployment's default model");
    let settings = Settings::load(&system).await?;
    settings.shown(&call.services).await
}

fn entries(entries: Vec<Entry>) -> Value {
    Value::Array(entries.into_iter().map(Entry::into_value).collect())
}

async fn list(call: Call, _: Value) -> Result<Value, Error> {
    let all = offered(&call, Mode::Shown, Purpose::Main).await?;
    let all = with_connections(&call, Mode::Shown, all).await?;
    Ok(entries(all))
}

fn purpose(input: &Value) -> Result<Purpose, Error> {
    Purpose::named(given(input, "role")).ok_or(Error::Missing)
}

async fn for_role(call: Call, input: Value) -> Result<Value, Error> {
    let all = for_purpose(&call, Mode::Shown, purpose(&input)?).await?;
    Ok(entries(all))
}

/// Refuses a client that was signed in as somebody else when the person asked.
fn check_person(call: &Call, input: &Value) -> Result<(), Error> {
    let expected = input.at("expectedUserId").as_str().unwrap_or_default();
    if expected.is_empty() || expected == call.actor.user_id {
        return Ok(());
    }
    Err(Refused::new("FORBIDDEN", 403, "Forbidden").into())
}

fn place(input: &Value) -> Place {
    Place {
        asked: input.at("scope").as_str().and_then(Holder::named),
        in_use: input.at("requireActiveOverride").is_truthy(),
    }
}

async fn view_role(call: Call, input: Value) -> Result<Value, Error> {
    check_person(&call, &input)?;
    roles::view(&call, purpose(&input)?, place(&input).asked).await
}

async fn set_role(call: Call, input: Value) -> Result<Value, Error> {
    check_person(&call, &input)?;
    let primary = match input.at("primary") {
        Value::Undefined => None,
        Value::Null => Some(None),
        primary => Some(Some(Wanted::read(primary))),
    };
    let patch = Patch {
        primary,
        backups: Wanted::list(input.at("backups")),
        replaced: None,
    };
    roles::set(&call, place(&input), purpose(&input)?, &patch).await
}

async fn replace_backup(call: Call, input: Value) -> Result<Value, Error> {
    check_person(&call, &input)?;
    let purpose = purpose(&input)?;
    let wanted = Wanted::read(input.at("choice"));
    roles::check(&call, purpose, &[&wanted.choice], false).await?;
    let patch = Patch {
        replaced: Some((given(&input, "key").to_owned(), wanted)),
        ..Patch::default()
    };
    roles::update(&call, place(&input), purpose.name(), &patch).await?;
    signal(&call);
    Ok(ok())
}

async fn set_backups(call: Call, input: Value) -> Result<Value, Error> {
    let saved = role(&call.db, &call.actor, "main", None).await?.backups;
    let mut backups = Wanted::list(&input).unwrap_or_default();
    for Wanted { choice, .. } in &mut backups {
        if choice.credential.is_some() || choice.offering.is_some() {
            continue;
        }
        let same: Vec<_> = saved
            .iter()
            .filter(|saved| saved.is_model(choice))
            .collect();
        if same.len() > 1 {
            let message = "Choose one funding connection";
            return Err(ClientError::new(Kind::Conflict, message).into());
        }
        if let Some(saved) = same.first() {
            choice.credential = saved.credential.clone();
            choice.offering = saved.offering.clone();
        }
    }
    let choices: Vec<_> = backups.iter().map(|wanted| &wanted.choice).collect();
    roles::check(&call, Purpose::Main, &choices, false).await?;
    let patch = Patch {
        backups: Some(backups),
        ..Patch::default()
    };
    let place = Place {
        asked: None,
        in_use: false,
    };
    roles::update(&call, place, "main", &patch).await?;
    signal(&call);
    Ok(ok())
}

async fn set_default(call: Call, input: Value) -> Result<Value, Error> {
    let thinking = input.at("thinkingLevel");
    let asked = default::Asked {
        provider: given(&input, "provider"),
        model: given(&input, "modelId"),
        thinking: (!thinking.is_undefined()).then(|| thinking.as_str()),
    };
    default::set(&call, &asked).await?;
    Ok(ok())
}

async fn save_settings(call: Call, input: Value) -> Result<Value, Error> {
    let (id, model) = (given(&input, "credentialId"), given(&input, "modelId"));
    let settings = input.at("settings").as_object().ok_or(Error::Missing)?;
    settings::save(&call, id, model, settings).await?;
    signal(&call);
    Ok(ok())
}

async fn probe_catalog(call: Call, input: Value) -> Result<Value, Error> {
    probe::of_catalog(&call, given(&input, "provider"), given(&input, "apiKey")).await
}

async fn probe_server(call: Call, input: Value) -> Result<Value, Error> {
    probe::of_server(&call, &input).await
}

async fn media_models(call: Call, input: Value) -> Result<Value, Error> {
    check_person(&call, &input)?;
    media::view(&call, place(&input).asked).await
}

async fn set_media(call: Call, input: Value) -> Result<Value, Error> {
    check_person(&call, &input)?;
    let purpose = media::Purpose::named(given(&input, "role")).ok_or(Error::Missing)?;
    let given = |name: &str| input.at(name).as_str().filter(|text| !text.is_empty());
    let chosen = given("credentialId").zip(given("modelId"));
    let place = place(&input);
    media::set(&call, place, purpose, chosen).await?;
    signal(&call);
    media::view(&call, place.asked).await
}
