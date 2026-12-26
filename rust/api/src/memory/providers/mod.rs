//! The service that bots of a Space remember in beside their own notes. Every account can connect
//! one that its Spaces follow, and a Space one of its own that takes its place. Mirrors
//! `apps/api/src/integrations/memory-provider-config.ts`.

mod kept;

use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_memory::{NEEDS_OPERATOR, Outside, Prepared, Provider, Values};

use crate::integrations::servers::address::network;
use crate::models::outside::Asker;
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};
use crate::spaces::overrides::Holder;
pub use kept::serves;
use kept::{Changes, Saved, Unread};

/// The copy that a call is about, which only the owner of a Space may change there: it holds what
/// every member's bots remember.
async fn copy(call: &Call, input: &Value, changes: bool) -> Result<Holder, Error> {
    let asked = input.at("scope").as_str().and_then(Holder::named);
    let copy = match asked {
        Some(copy) => copy,
        None if kept::has_own(call).await? => Holder::Space,
        None => Holder::Account,
    };
    if changes && copy == Holder::Space {
        let actor = &call.actor;
        crate::spaces::require_owner(&call.db, &actor.space_id, &actor.user_id).await?;
    }
    Ok(copy)
}

fn text<'a>(input: &'a Value, name: &str) -> Option<&'a str> {
    input.at(name).as_str().filter(|text| !text.is_empty())
}

fn values(input: &Value, name: &str) -> Values {
    let given = input.at(name).as_object().into_iter();
    let given = given.flat_map(|given| given.iter());
    let given = given.filter_map(|(name, value)| Some((name.to_owned(), value.as_str()?.into())));
    given.collect()
}

fn refused(failure: Failure) -> Error {
    Refused::new("BAD_REQUEST", 400, &failure.message).into()
}

fn forbidden() -> Error {
    Refused::new("FORBIDDEN", 403, "Forbidden").into()
}

fn not_connected() -> Error {
    ClientError::new(Kind::NotFound, "No memory provider is connected.").into()
}

/// What is connected, or null.
pub async fn read(call: &Call, input: &Value) -> Result<Value, Error> {
    let saved = match copy(call, input, false).await? {
        Holder::Space => kept::of_space(call).await?,
        // One that opens but holds no connection shows as none, so that connecting replaces it.
        Holder::Account => match kept::of_account(call).await? {
            Ok(saved) => saved,
            Err(Unread { failure, .. }) => {
                let message = "Account memory provider could not be read";
                warn(call, message, &failure);
                None
            }
        },
    };
    Ok(saved.map_or(Value::Null, |saved| saved.shown()))
}

fn warn(call: &Call, message: &str, failure: &Failure) {
    let given = [("error.message", failure.message.as_str().into())];
    call.services.log.warn(message, &given);
}

/// What is connected now, where it has to be readable.
async fn current(call: &Call, copy: Holder) -> Result<Option<Saved>, Error> {
    match copy {
        Holder::Space => kept::of_space(call).await,
        Holder::Account => Ok(kept::of_account(call)
            .await?
            .map_err(|unread| unread.failure)?),
    }
}

/// Connects a provider in place of any other.
pub async fn connect(call: &Call, input: &Value) -> Result<Value, Error> {
    let copy = copy(call, input, true).await?;
    let expects_none = input.at("expectedEmpty").is_truthy();
    let changes = match copy {
        Holder::Space if expects_none => Changes::Nothing,
        Holder::Account if expects_none => match kept::of_account(call).await? {
            Ok(Some(_)) => return Err(kept::changed()),
            Ok(None) => Changes::Nothing,
            Err(unread) => Changes::Unread(unread.secret),
        },
        _ => Changes::Any,
    };
    let provider = text(input, "provider").unwrap_or_default();
    let (settings, credentials) = (values(input, "settings"), values(input, "credentials"));
    let prepared = prepare(call, provider, settings, credentials).await?;
    let saved = Saved::new(provider, prepared, input.at("defaultMemoryScope").as_str());
    let saved = match copy {
        Holder::Space => kept::save_in_space(call, saved, changes).await?,
        Holder::Account => kept::save_in_account(call, saved, changes).await?,
    };
    Ok(saved.shown())
}

/// Tries a connection, as far as this deployment allows asking its server.
async fn prepare(
    call: &Call,
    provider: &str,
    settings: Values,
    credentials: Values,
) -> Result<Prepared, Error> {
    let outside = Outside {
        plain: call.services.outside.plain.clone(),
        network: network(&Asker::of(call)),
    };
    let may = outside.network.allow_private;
    let provider = Provider::named(provider).map_err(refused)?;
    provider.check(&settings).map_err(refused)?;
    // Where a server is shows by the addresses it has, and no credential goes out before.
    let settings = provider.classify(settings, &outside).await;
    let settings = settings.map_err(refused)?;
    if !may && provider.needs_operator(&settings) {
        return Err(forbidden());
    }
    let prepared = provider.prepare(&settings, &credentials, &outside).await;
    let prepared = prepared.map_err(|failure| match failure.is(NEEDS_OPERATOR) {
        true => forbidden(),
        false => refused(failure),
    })?;
    if !may && provider.needs_operator(&prepared.settings) {
        return Err(forbidden());
    }
    Ok(prepared)
}

/// Changes the settings of what is connected. Credentials that are not given stay, unless the
/// connection moves to where they could read something else.
pub async fn update(call: &Call, input: &Value) -> Result<Value, Error> {
    let copy = copy(call, input, true).await?;
    let saved = current(call, copy).await?;
    kept::check(text(input, "expectedConnection"), saved.as_ref())?;
    let mut saved = saved.ok_or_else(not_connected)?;
    let mut given = values(input, "settings");
    let provider = Provider::named(&saved.provider).map_err(refused)?;
    let moves = provider.target(&given).map_err(refused)?
        != provider.target(&saved.settings).map_err(refused)?;
    let stored = saved.credentials(call).await;
    let mut entered = values(input, "credentials");
    if !moves {
        entered.retain(|_, value| !value.is_empty());
        match &stored {
            Ok(stored) => {
                let mut all = stored.clone();
                all.extend(entered);
                entered = all;
            }
            Err(error) if entered.is_empty() => return Err(error.clone().into()),
            // A key that cannot be read must not stop an owner who has another.
            Err(failure) => {
                let message = "Stored memory provider credentials could not be read";
                warn(call, message, failure);
            }
        }
    }
    let mut settings = provider.kept(&saved.settings);
    if let Some(address) = saved.settings.get("baseUrl").filter(|_| !moves) {
        given.insert("baseUrl".into(), address.clone());
    }
    settings.extend(given);
    let prepared = prepare(call, &saved.provider, settings, entered).await?;
    let same = stored.is_ok_and(|stored| stored == prepared.credentials);
    let changes = Changes::This {
        secret: std::mem::take(&mut saved.secret),
        at: saved.at,
        stays: same,
    };
    let next = Saved::new(&saved.provider, prepared, Some(&saved.scope));
    let next = match copy {
        Holder::Space => kept::save_in_space(call, next, changes).await?,
        Holder::Account => kept::save_in_account(call, next, changes).await?,
    };
    Ok(next.shown())
}

/// Changes whether bots remember apart from each other unless they say otherwise.
pub async fn set_scope(call: &Call, input: &Value) -> Result<Value, Error> {
    let scope = input.at("defaultMemoryScope").as_str().unwrap_or_default();
    let expected = text(input, "expectedConnection");
    if copy(call, input, true).await? == Holder::Space {
        let saved = kept::set_scope_in_space(call, scope, expected).await?;
        return Ok(saved.ok_or_else(not_connected)?.shown());
    }
    let saved = current(call, Holder::Account).await?;
    kept::check(expected, saved.as_ref())?;
    let mut saved = saved.ok_or_else(not_connected)?;
    let changes = Changes::This {
        secret: saved.secret.clone(),
        at: saved.at,
        stays: false,
    };
    saved.scope = scope.to_owned();
    let saved = kept::save_in_account(call, saved, changes).await?;
    Ok(saved.shown())
}

pub async fn disconnect(call: &Call, input: &Value) -> Result<(), Error> {
    let expected = text(input, "expectedConnection");
    if copy(call, input, true).await? == Holder::Space {
        return kept::remove_from_space(call, expected).await;
    }
    let saved = match expected {
        Some(_) => current(call, Holder::Account).await?,
        None => None,
    };
    kept::check(expected, saved.as_ref())?;
    kept::remove_from_account(call, saved.map(|saved| saved.secret)).await
}
