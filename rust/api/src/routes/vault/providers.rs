//! `credentialProviders/*`: the password managers a member's logins come from. Mirrors
//! `apps/api/src/routes/credential-providers.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::js;
use serde_json::json;
use url::Url;

use super::scope;
use crate::auth::confirmation;
use crate::routes::{given, ok};
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::vault::items::{Labels, new_name};
use crate::vault::logins::kept::{Connection, connection, connections, not_found};
use crate::vault::logins::{self, Failed, Login, Pointer, host, origins, site, sites};
use crate::vault::save::Provided;
use crate::vault::{Refusal, Scope};

pub const PROCEDURES: [(&str, Handler); 7] = procedures![
    "credentialProviders/connect" => connect,
    "credentialProviders/createPairing" => pair,
    "credentialProviders/disconnect" => disconnect,
    "credentialProviders/logins" => list,
    "credentialProviders/saveLogin" => save,
    "credentialProviders/status" => status,
    "credentialProviders/sync" => sync,
];

const UNAVAILABLE: &str = "This provider isn't available here.";
const UNSAVED: &str = "The login was not saved.";

fn refused(message: &str) -> Error {
    ClientError::new(Kind::BadRequest, message).into()
}

fn unsaved() -> Error {
    ClientError::new(Kind::Conflict, UNSAVED).into()
}

/// The providers the member may connect, for what makes no sense without any.
fn available(call: &Call) -> Result<Vec<String>, Error> {
    let origins = origins(call);
    if origins.is_empty() {
        let message = "Provider logins aren't available here.";
        return Err(ClientError::new(Kind::NotFound, message).into());
    }
    Ok(origins)
}

async fn own(call: &Call, input: &Value) -> Result<Connection, Error> {
    let found = connection(call, given(input, "connectionId")).await?;
    found.ok_or_else(not_found)
}

async fn view(call: &Call, connection: &Connection) -> Result<Value, Error> {
    let is_allowed = origins(call).contains(&connection.origin);
    let listed = connection.catalog(call).await?;
    let (synced, items) = match listed {
        Some(listed) => (listed.synced, listed.items),
        None => (None, Vec::new()),
    };
    Ok(Object::from_iter([
        ("id", Value::from(connection.id.as_str())),
        ("label", connection.label.as_str().into()),
        ("origin", connection.origin.as_str().into()),
        ("paired", connection.key().is_some().into()),
        ("allowed", is_allowed.into()),
        ("createdAt", connection.created.as_str().into()),
        ("syncedAt", synced.map_or(Value::Null, Value::from)),
        ("items", items.into()),
    ])
    .into())
}

fn shown(login: &Login) -> Value {
    let Pointer {
        connection,
        item,
        fields,
        ..
    } = &login.pointer;
    Object::from_iter([
        ("name", Value::from(login.name.as_str())),
        ("title", login.title.as_str().into()),
        ("note", login.note.as_str().into()),
        ("site", login.origin.as_str().into()),
        ("connectionId", connection.as_str().into()),
        ("itemId", item.as_str().into()),
        ("fields", fields.clone()),
        ("updatedAt", login.updated.iso().into()),
    ])
    .into()
}

async fn record(call: &Call, what: &'static str, procedure: &str, connection: &Connection) {
    let metadata = json!({
        "procedure": format!("credentialProviders.{procedure}"),
        "kind": "credential_provider",
        "connectionId": connection.id,
    });
    logins::record(call, what, metadata).await;
}

async fn status(call: Call, _: Value) -> Result<Value, Error> {
    let origins = origins(&call);
    logins::refresh(&Scope::new(&call, None)).await;
    let mut shown = Vec::new();
    for connection in connections(&call).await? {
        shown.push(view(&call, &connection).await?);
    }
    Ok(Object::from_iter([
        ("available", Value::from(!origins.is_empty())),
        ("origins", origins.into()),
        ("connections", shown.into()),
    ])
    .into())
}

async fn connect(call: Call, input: Value) -> Result<Value, Error> {
    let origins = available(&call)?;
    let origin = site(js::trim(given(&input, "origin")));
    let origin = origin.filter(|origin| origins.contains(origin));
    let origin = origin.ok_or_else(|| refused(UNAVAILABLE))?;
    // The id travels in the string that pairs a provider.
    let user = call.actor.user_id.as_bytes();
    let mut allowed = user
        .iter()
        .map(|one| one.is_ascii_alphanumeric() || matches!(one, b'_' | b'-'));
    if !(1..=128).contains(&user.len()) || !allowed.all(|allowed| allowed) {
        return Err(refused("This account can't pair a provider."));
    }
    let connection = Connection::new(given(&input, "label"), origin)?;
    connection.add(&call).await?;
    record(&call, "credential.created", "connect", &connection).await;
    view(&call, &connection).await
}

async fn pair(call: Call, input: Value) -> Result<Value, Error> {
    let origins = available(&call)?;
    confirmation::require(&call).await?;
    let connection = own(&call, &input).await?;
    if !origins.contains(&connection.origin) || connection.is_revoked() {
        return Err(refused(UNAVAILABLE));
    }
    let pairing = connection.clone().pair(&call).await?;
    record(&call, "credential.changed", "createPairing", &connection).await;
    Ok(Object::from_iter([("pairing", pairing)]).into())
}

async fn sync(call: Call, input: Value) -> Result<Value, Error> {
    let origins = available(&call)?;
    let connection = own(&call, &input).await?;
    if connection.key().is_none() || !origins.contains(&connection.origin) {
        return Err(refused("Pair this provider first."));
    }
    let read = logins::read(&call, &connection).await;
    read.map_err(Failed::into_error)?;
    logins::mirror(&Scope::new(&call, None)).await?;
    view(&call, &connection).await
}

async fn disconnect(call: Call, input: Value) -> Result<Value, Error> {
    let connection = own(&call, &input).await?;
    connection.remove(&call).await?;
    logins::forget(&call, &connection.id).await?;
    record(&call, "credential.deleted", "disconnect", &connection).await;
    Ok(ok())
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    if origins(&call).is_empty() {
        return Ok(Vec::<Value>::new().into());
    }
    let scope = scope(&call, &input);
    logins::refresh(&scope).await;
    let logins = logins::list(&scope).await?;
    Ok(logins.iter().map(shown).collect::<Vec<_>>().into())
}

async fn save(call: Call, input: Value) -> Result<Value, Error> {
    let origins = available(&call)?;
    let scope = scope(&call, &input);
    let text = |name| input.at(name).as_str();
    let (title, note) = (text("title"), text("note"));
    let name = match text("name") {
        Some(name) => {
            let login = logins::find(&scope, name).await?.ok_or_else(|| {
                Error::from(ClientError::new(Kind::NotFound, "Provider login not found"))
            })?;
            change(&scope, &login, title, note).await?;
            name.to_owned()
        }
        None => add(&scope, &origins, &input).await?,
    };
    let saved = logins::find(&scope, &name).await?;
    Ok(shown(&saved.ok_or_else(unsaved)?))
}

async fn change(
    scope: &Scope<'_>,
    login: &Login,
    title: Option<&str>,
    note: Option<&str>,
) -> Result<(), Error> {
    let mut pointer = login.pointer.clone();
    let differs = |given: Option<&str>, saved: &str| given.is_some_and(|given| given != saved);
    // One the person renamed or noted is theirs, so it stays when its item goes.
    if differs(title, &login.title) || differs(note, &login.note) {
        pointer.is_listed = false;
    }
    let listed = match connection(scope.call, &pointer.connection).await? {
        Some(connection) => connection.catalog(scope.call).await?,
        None => None,
    };
    if let Some(item) = listed
        .as_ref()
        .and_then(|listed| listed.item(&pointer.item))
    {
        pointer.has_code = item.at("code").is_truthy();
    }
    let labels = Labels {
        title: Some(title.unwrap_or(&login.title)),
        note,
        ..Labels::default()
    };
    // Only over what was read, so that fields a sync changed meanwhile are kept.
    let by = Provided {
        over: Some(login),
        lease: None,
    };
    let saved = logins::store(scope, &login.name, &login.origin, &pointer, &labels, by).await;
    saved.map_err(|refusal| match refusal {
        Refusal::Taken => unsaved(),
        refusal => refusal.into_error(),
    })
}

/// Saves an item of a provider for one of its sites, and says under which name.
async fn add(scope: &Scope<'_>, origins: &[String], input: &Value) -> Result<String, Error> {
    let text = |name| input.at(name).as_str().filter(|text| !text.is_empty());
    let (Some(_), Some(id), Some(wanted)) = (text("connectionId"), text("itemId"), text("site"))
    else {
        return Err(refused("Pick a provider item and its site."));
    };
    let connection = own(scope.call, input).await?;
    if !origins.contains(&connection.origin) {
        return Err(refused(UNAVAILABLE));
    }
    let listed = connection.catalog(scope.call).await?;
    let item = listed.as_ref().and_then(|listed| listed.item(id));
    let wanted = Url::parse(wanted).map(|url| url.origin().ascii_serialization());
    let picked = item.zip(wanted.ok());
    let picked = picked.filter(|(item, wanted)| sites(item).contains(wanted));
    let (item, site) = picked.ok_or_else(|| refused("Pick one of the item's HTTPS sites."))?;
    let title = input.at("title").as_str();
    let title = title.map_or_else(|| host(&site), str::to_owned);
    let name = new_name(scope, &title, "login").await?;
    let labels = Labels {
        title: Some(&title),
        note: input.at("note").as_str(),
        ..Labels::default()
    };
    let by = Provided {
        over: None,
        lease: None,
    };
    let pointer = Pointer::at(&connection.id, item);
    let saved = logins::store(scope, &name, &site, &pointer, &labels, by).await;
    saved.map_err(Refusal::into_error)?;
    Ok(name)
}
