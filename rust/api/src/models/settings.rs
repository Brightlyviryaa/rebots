//! Saves how one model of a member's connection runs. Mirrors `saveConnectionModelSettings` in
//! `apps/api/src/models/model-credentials.ts`.

use rakazo_contract::value::{Object, Value};
use rakazo_core::js::trim;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;

use super::catalog::COMPATIBLE;
use super::entry::{Said, WINDOW};
use super::refresh::change;
use super::roles::bad;
use super::secret::{SERVER, SIGNED_IN, Stored, enabled, field, kind};
use super::server::{OUTPUT, Server, leaves_room};
use super::{CONNECTION, Listed, require_own};
use crate::rpc::Call;
use crate::rpc::error::{Error, Refused};

/// How many models of a connection can have settings of their own.
const MODELS_MAX: usize = 200;
const LIMITS: [&str; 2] = ["maxTokens", "contextWindow"];

fn gone() -> Error {
    Refused::new("NOT_FOUND", 404, "Connection not found").into()
}

/// What limits a model where its settings name no limits.
fn usual_limits(call: &Call, provider: &str, model: &str) -> Object {
    if provider == COMPATIBLE {
        return Object::from_iter([("maxTokens", OUTPUT), ("contextWindow", WINDOW)]);
    }
    let catalog = &call.services.site.models.catalog;
    let entry = catalog.get(provider, model).cloned();
    let entry = entry.or_else(|| catalog.live(provider, model, &Said::default()));
    let limits = entry.map(|entry| LIMITS.map(|name| (name, entry.get(name).clone())));
    limits.into_iter().flatten().collect()
}

/// Whether the connection has settings from before each model had its own, which a model without
/// any would go back to.
fn has_shared_settings(stored: &Stored) -> bool {
    let has = |name: &str| !field(stored, name).is_undefined();
    let of_server = || {
        let seeing = field(stored, "visionModelIds").as_array();
        has("reasoning")
            || has("maxImagesPerPrompt")
            || seeing.is_none_or(|models| !models.is_empty())
    };
    has("maxTokens")
        || kind(stored) != SIGNED_IN && has("contextWindow")
        || kind(stored) == SERVER && of_server()
}

/// The connection with other settings for one of its models.
fn with(stored: Stored, model: &str, settings: &Object) -> Result<Stored, Error> {
    let model = trim(model);
    let before = field(&stored, "models").as_object();
    let count = before.map_or(0, Object::len);
    let others = before.into_iter().flat_map(Object::iter);
    let others = others.filter(|(id, _)| *id != model);
    let mut models: Object = others.map(|(id, own)| (id, own.clone())).collect();
    if !settings.is_empty() || has_shared_settings(&stored) {
        models.insert(model, settings.clone());
    }
    if models.len() > MODELS_MAX && models.len() > count {
        let message = "Too many models on this connection have their own settings";
        return Err(bad(message));
    }
    let kept = stored.iter().filter(|(name, _)| *name != "models");
    let mut next: Stored = kept.map(|(name, value)| (name, value.clone())).collect();
    if !models.is_empty() {
        next.insert("models", models);
    }
    Ok(next)
}

pub async fn save(call: &Call, id: &str, model: &str, settings: &Object) -> Result<(), Error> {
    require_own(call).await?;
    let sql = format!(r#"{CONNECTION}$1::text IS NOT NULL AND credential."id" = $3"#);
    let params: [&dyn Param; 3] = [&call.actor.space_id, &call.actor.user_id, &id];
    let row = call.db.first(&sql, &params).await?.ok_or_else(gone)?;
    let connection = Listed::read(&row)?.connection;
    let has = change(call, &connection.secret_id, |stored| {
        let server = Server {
            models: &call.services.site.models,
            stored: &stored,
            model: connection.default_model.as_deref(),
            sees: connection.sees,
        };
        let names_models = kind(&stored) == SERVER && enabled(&stored).is_some();
        // Those of a model that is gone can still be taken away.
        if names_models && !settings.is_empty() && !server.enabled().iter().any(|id| id == model) {
            return Err(bad("Unknown model for that connection"));
        }
        let given = |name: &&str| {
            settings
                .get(name)
                .is_some_and(|value| *value != Value::Undefined)
        };
        if LIMITS.iter().any(given) {
            let mut limits = usual_limits(call, &connection.provider, model);
            for name in LIMITS.iter().filter(|name| given(name)) {
                limits.insert(*name, settings.get(name).cloned().unwrap_or_default());
            }
            if !leaves_room(&limits) {
                return Err(bad(
                    "Maximum output tokens must be below the context limit.",
                ));
            }
        }
        with(stored, model, settings)
    });
    if has.await? { Ok(()) } else { Err(gone()) }
}
