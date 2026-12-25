//! Picks the main model and the connection it runs on at once. Mirrors `models.setDefault` in
//! `apps/api/src/routes/models.ts`.

use std::cmp::Reverse;
use std::collections::HashMap;

use futures_util::future::try_join_all;
use rakazo_db::query::{Isolation, Options, Queries, retry_conflicts};
use rakazo_db::value::{Param, Timestamp};

use super::access::{is_restricted, runs_with};
use super::catalog::{COMPATIBLE, usable};
use super::display::secret;
use super::outside::Asker;
use super::reads::of_account;
use super::roles::{
    Patch, Thinking, UNKNOWN, Wanted, bad, check_provider, check_runs, conflict, program, signal,
    thinking, write,
};
use super::secret::{CLI, THINKING, enabled, kind};
use super::{Choice, Listed, every, newest, pins, require_own, role};
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};
use crate::spaces::overrides::{Holder, Setting};

const NOT_SIGNED_IN_FOR: &str =
    "This model is not available with your current sign-in. Choose another model in Settings.";
const NOT_IN_PROGRAM: &str = "Choose a model offered by this local CLI connection.";
const CHANGED: &str = "Model credentials changed; retry.";

/// The model that was asked for.
pub struct Asked<'a> {
    pub provider: &'a str,
    /// Its id as it was sent.
    pub model: &'a str,
    /// How much it thinks. Nothing keeps what is saved for the model.
    pub thinking: Option<Option<&'a str>>,
}

/// Whether a connection can run the model.
enum Runs {
    Unreadable,
    Not(&'static str),
    Yes,
}

/// The connections to try, the best first: those already saved with the model, or else the one
/// last saved, and those that would give up another model for it at the end.
fn candidates(mut all: Vec<Listed>, model: &str) -> Vec<Listed> {
    all.sort_by_key(newest);
    let (mut saved, rest): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|one| one.preference.is_some());
    saved.sort_by_key(|one| {
        let at = one.preference.as_ref().map(|(_, at)| *at);
        Reverse((at, one.connection.id.clone()))
    });
    let has = |one: &Listed| one.connection.default_model.as_deref() == Some(model);
    if saved.iter().any(has) {
        saved.retain(has);
        return saved;
    }
    let mut saved = saved.into_iter();
    let mut ordered: Vec<_> = saved.next().into_iter().collect();
    let (other, none): (Vec<_>, Vec<_>) =
        saved.partition(|one| one.connection.default_model.is_some());
    ordered.extend(none.into_iter().chain(rest).chain(other));
    ordered
}

/// Whether the connection of a secret can run the model, with the secret as it was stored then.
async fn runs(
    call: &Call,
    id: &str,
    provider: &str,
    model: &str,
) -> Result<(Option<String>, Runs), Error> {
    let Some(secret) = secret(call, id).await? else {
        return Ok((None, Runs::Unreadable));
    };
    let stored = secret.stored(call, "selection").await;
    let answer = |runs| Ok((Some(secret.sealed), runs));
    let Some(stored) = stored else {
        return answer(Runs::Unreadable);
    };
    if kind(&stored) == CLI {
        let offered = enabled(&stored).unwrap_or_default();
        let model = usable(Some(model));
        let has = offered.iter().any(|id| Some(id.as_str()) == model);
        return answer(if has {
            Runs::Yes
        } else {
            Runs::Not(NOT_IN_PROGRAM)
        });
    }
    if runs_with(provider, model, Some(kind(&stored)), None) {
        return answer(Runs::Yes);
    }
    let listed = of_account(&Asker::of(call), id, &stored, true).await;
    let has = listed.is_some_and(|listed| listed.iter().any(|listed| listed.id == model));
    answer(if has {
        Runs::Yes
    } else {
        Runs::Not(NOT_SIGNED_IN_FOR)
    })
}

/// The closest level to the one asked for that the model has, a higher one first.
fn closest(level: &str, levels: Option<&[String]>) -> Option<String> {
    if matches!(level, "" | "off") {
        return None;
    }
    let Some(levels) = levels else {
        return Some(level.to_owned());
    };
    let at = THINKING.iter().position(|known| *known == level)?;
    let (lower, higher) = THINKING.split_at(at);
    let mut nearest = higher.iter().chain(lower.iter().rev());
    let has = |known: &&&str| **known != "off" && levels.iter().any(|level| level == **known);
    nearest.find(has).map(|level| (*level).to_owned())
}

/// Where the model is already picked as the main one or as one of its backups.
async fn saved(db: &impl Queries, call: &Call, asked: &Choice) -> Result<Vec<Choice>, Error> {
    let main = role(db, &call.actor, "main", None).await?;
    let choices = main.primary.into_iter().chain(main.backups);
    Ok(choices.filter(|choice| choice.is_model(asked)).collect())
}

/// Refuses a model that a server of the member's own does not have, and to give up one that
/// something else still runs.
async fn check_server(call: &Call, model: &str, thinking: &Thinking) -> Result<(), Error> {
    let is_listed = |id: &str| {
        let listed = thinking.listed.as_ref();
        listed.is_some_and(|listed| listed.iter().any(|known| known == id))
    };
    let mut enabled = thinking.enabled.iter();
    if thinking.listed.is_some() && !enabled.clone().any(|id| id == model) {
        return Err(bad(UNKNOWN));
    }
    match enabled.find(|id| *id != model && !is_listed(id)) {
        Some(given_up) => pins::refuse(call, given_up).await,
        None => Ok(()),
    }
}

pub async fn set(call: &Call, asked: &Asked<'_>) -> Result<(), Error> {
    require_own(call).await?;
    check_provider(call, asked.provider)?;
    let model = usable(Some(asked.model)).ok_or_else(|| bad("Choose a model"))?;
    if let Some(program) = program(asked.provider) {
        check_runs(call, program).await?;
    }
    let choice = Choice::of(asked.provider, model);
    retry_conflicts(|| set_once(call, asked, &choice)).await?;
    signal(call);
    Ok(())
}

async fn set_once(call: &Call, asked: &Asked<'_>, choice: &Choice) -> Result<(), Error> {
    let (actor, provider) = (&call.actor, asked.provider);
    let model = choice.model.as_str();
    // What is in the connections is read before the transaction, which only makes sure that they
    // are still the same.
    let known = candidates(every(&call.db, actor, provider).await?, model);
    let known = known.iter().map(|one| async {
        let id = one.connection.secret_id.clone();
        let runs = runs(call, &id, provider, asked.model).await?;
        Ok::<_, Error>((id, runs))
    });
    let known: HashMap<_, _> = try_join_all(known).await?.into_iter().collect();
    let thinks = match asked.thinking {
        Some(level) => level.is_some_and(|level| !level.is_empty()),
        None => {
            let saved = saved(&call.db, call, choice).await?;
            saved.iter().any(|choice| choice.thinking.is_some())
        }
    };
    let of_server = provider == COMPATIBLE;
    let thinking = if thinks || of_server {
        thinking(call, &Choice::of(provider, asked.model)).await?
    } else {
        Thinking::default()
    };
    if of_server {
        check_server(call, model, &thinking).await?;
    }
    let options = Options {
        isolation: Isolation::Serializable,
        ..Options::default()
    };
    let tx = call.db.begin(options).await?;
    let all = candidates(every(&tx, actor, provider).await?, model);
    if all.is_empty() {
        let message = format!("No model credential is connected for {provider}.");
        return Err(Refused::new("NOT_FOUND", 404, message).into());
    }
    let sealed = async |id: &str| {
        let sql = r#"SELECT "ciphertext" FROM "secrets"
            WHERE "id" = $1 AND "userId" = $2 AND "spaceId" IS NULL"#;
        let row = tx.first(sql, &[&id, &actor.user_id]).await?;
        let sealed: Option<String> = row.map(|row| row.try_get(0)).transpose()?;
        Ok::<_, Error>(sealed)
    };
    if let Some((id, before)) = &thinking.secret
        && sealed(id).await?.as_ref() != Some(before)
    {
        return Err(conflict(CHANGED));
    }
    let (mut ready, mut refused, mut readable) = (Vec::new(), None, false);
    for one in &all {
        let id = &one.connection.secret_id;
        let now = sealed(id).await?;
        let Some((_, runs)) = known.get(id).filter(|(before, _)| *before == now) else {
            return Err(conflict(CHANGED));
        };
        match runs {
            Runs::Unreadable => continue,
            Runs::Not(why) => refused = refused.or(Some(*why)),
            // The model was looked for on the connection that serves it, so no other will do.
            Runs::Yes if of_server && thinking.secret.as_ref().is_some_and(|(of, _)| of != id) => {}
            Runs::Yes => ready.push(&one.connection),
        }
        readable = true;
    }
    let mut ready = ready.into_iter();
    let chosen = ready.next().map(|first| {
        // One that also has a model few connections can run keeps it.
        let models = &call.services.site.models;
        let keeps = first.default_model.as_deref().is_some_and(|own| {
            own != model && is_restricted(provider, own) && models.catalog.has(provider, own)
        });
        ready.next().filter(|_| keeps).unwrap_or(first)
    });
    let unread = all.first().map(|one| &one.connection);
    let unread = unread.filter(|_| !readable && program(provider).is_none());
    let Some(connection) = chosen.or(unread) else {
        return Err(bad(refused.unwrap_or(NOT_SIGNED_IN_FOR)));
    };
    let level = match asked.thinking {
        Some(level) => level.map(str::to_owned),
        None => {
            let saved = saved(&tx, call, choice).await?;
            let own = |choice: &&Choice| choice.credential.as_ref() == Some(&connection.id);
            let one = saved.iter().find(own).or(saved.first());
            one.and_then(|choice| choice.thinking.clone())
        }
    };
    let level = level.filter(|level| !level.is_empty());
    if level.is_some() && !thinks {
        return Err(conflict("Model preferences changed; retry."));
    }
    let level = level.and_then(|level| closest(&level, thinking.levels.as_deref()));
    let primary = Choice {
        thinking: level.clone(),
        credential: Some(connection.id.clone()),
        ..choice.clone()
    };
    let patch = Patch {
        primary: Some(Some(Wanted::whole(primary))),
        ..Patch::default()
    };
    let holder = Holder::in_use(&tx, actor, Setting::Models, None).await?;
    write(&tx, actor, "main", holder, &patch).await?;
    // Older apps edit one model per connection here, so that it becomes the connection's own.
    let sql = r#"INSERT INTO "user_model_preferences"
            ("userId", "credentialId", "modelId", "thinkingLevel", "createdAt", "updatedAt")
        VALUES ($1, $2, $3, $4, $5, $5)
        ON CONFLICT ("userId", "credentialId") DO UPDATE SET "modelId" = EXCLUDED."modelId",
            "thinkingLevel" = EXCLUDED."thinkingLevel", "updatedAt" = EXCLUDED."updatedAt""#;
    let now = Timestamp::now();
    let params: [&dyn Param; 5] = [&actor.user_id, &connection.id, &model, &level, &now];
    tx.execute(sql, &params).await?;
    tx.commit().await?;
    Ok(())
}
