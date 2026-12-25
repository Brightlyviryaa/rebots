//! The connections a member sees in settings. Mirrors
//! `packages/adapters/src/models/model-credential-list.ts` and `modelCredentialDto` beside it.

use std::cmp::Reverse;
use std::collections::HashMap;

use futures_util::future::try_join_all;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::trim;
use rakazo_db::Row;
use rakazo_db::query::Queries;
use rakazo_db::value::{Param, Timestamp};

use super::catalog::{COMPATIBLE, SignIn, canonical, provider};
use super::display::{SECRET, Secret};
use super::secret::{CLI, KEY, SERVER, SIGNED_IN, Stored, enabled, field, kind};
use super::server::{Server, distinct, preset};
use super::{Connections, Main, OWN_ALLOWED};
use crate::rpc::Call;
use crate::rpc::error::Error;

/// How long before a sign-in ends its member hears of it, in milliseconds.
const WARN_BEFORE: f64 = 4.0 * 24.0 * 3_600_000.0;

struct Listed {
    id: String,
    provider: String,
    label: String,
    secret_id: String,
    sees: bool,
    /// The model it was last saved with, its thinking, and when.
    preference: Option<(Option<String>, Option<String>, Timestamp)>,
}

impl Listed {
    fn read(row: &Row) -> Result<Self, Error> {
        let saved: Option<Timestamp> = row.try_get(7)?;
        let (model, thinking) = (row.try_get(5)?, row.try_get(6)?);
        Ok(Self {
            id: row.try_get(0)?,
            provider: row.try_get(1)?,
            label: row.try_get(2)?,
            secret_id: row.try_get(3)?,
            sees: row.try_get(4)?,
            preference: saved.map(|saved| (model, thinking, saved)),
        })
    }
}

/// A connection with the model it is shown with.
struct Shown<'a> {
    listed: &'a Listed,
    main: bool,
    model: Option<&'a str>,
    thinking: Option<&'a str>,
    stored: Option<&'a Stored>,
    /// When its secret was last replaced.
    connected: Option<Timestamp>,
}

/// When a sign-in will end, once that is near.
fn ending(
    stored: &Stored,
    sign_in: Option<&SignIn>,
    connected: Option<Timestamp>,
) -> Option<Timestamp> {
    if kind(stored) != SIGNED_IN || field(stored, "reconnectRequired").is_truthy() {
        return None;
    }
    let lifetime = sign_in.and_then(|sign_in| sign_in.lifetime_ms);
    let ends = field(stored, "signInExpiresAt").as_number().or_else(|| {
        let connected = connected?.0 as f64;
        lifetime.map(|lifetime| connected + lifetime)
    })?;
    let warn = sign_in.and_then(|sign_in| sign_in.warn_before_ms);
    let near = ends - Timestamp::now().0 as f64 <= warn.unwrap_or(WARN_BEFORE);
    near.then_some(Timestamp(ends.trunc() as i64))
}

impl Shown<'_> {
    fn credential(&self, call: &Call) -> Object {
        let listed = self.listed;
        let known = provider(&listed.provider);
        let mut credential: Object = [
            ("id", Value::from(listed.id.as_str())),
            ("provider", canonical(&listed.provider).into()),
            ("label", listed.label.as_str().into()),
            ("isDefault", self.main.into()),
        ]
        .into_iter()
        .collect();
        if known.is_some_and(|known| known.preserve_model_order) {
            credential.insert("preserveModelOrder", true);
        }
        if let Some(model) = self.model.filter(|model| !model.is_empty()) {
            credential.insert("modelId", model);
        }
        if let Some(thinking) = self.thinking.filter(|level| !level.is_empty()) {
            credential.insert("thinkingLevel", thinking);
        }
        let has_key = self
            .stored
            .is_some_and(|stored| match stored.get("hasKey") {
                Some(has) => has.is_truthy(),
                None => ["key", "apiKey"].iter().any(|name| {
                    let key = field(stored, name).as_str();
                    key.is_some_and(|key| !trim(key).is_empty())
                }),
            });
        credential.insert("hasKey", has_key);
        let server = listed.provider == COMPATIBLE;
        if server {
            credential.insert("supportsImages", listed.sees);
        }
        let Some(stored) = self.stored else {
            return credential;
        };
        credential.insert("authKind", kind(stored));
        if !server {
            self.account(&mut credential, stored);
        } else if kind(stored) == SERVER {
            self.server(call, &mut credential, stored);
        }
        credential
    }

    /// What is shown of an account with a provider.
    fn account(&self, credential: &mut Object, stored: &Stored) {
        let sign_in = provider(&self.listed.provider).and_then(|known| known.sign_in.as_ref());
        if let Some(ends) = ending(stored, sign_in, self.connected) {
            credential.insert("signInExpiresAt", ends.iso());
        }
        let mut keep = |names: &[&str]| {
            for name in names {
                let value = field(stored, name);
                if !value.is_undefined() {
                    credential.insert(*name, value.clone());
                }
            }
        };
        keep(&["maxTokens"]);
        match kind(stored) {
            SIGNED_IN => keep(&["reconnectRequired"]),
            KEY => {
                keep(&["cacheCapabilities", "contextWindow"]);
                keep(&["accountId", "gatewayId", "projectId", "region"]);
                keep(&["zeroDataRetention"]);
            }
            _ => keep(&["cacheCapabilities", "contextWindow", "modelThinkingLevels"]),
        }
        if let Some(listed) = enabled(stored).filter(|_| kind(stored) == CLI) {
            let mut ids: Vec<&str> = Vec::new();
            for id in self
                .model
                .into_iter()
                .chain(listed.iter().map(String::as_str))
            {
                if !trim(id).is_empty() && !ids.contains(&id) {
                    ids.push(id);
                }
            }
            credential.insert("enabledModelIds", ids);
        }
        if let Some(models) = stored.get("models") {
            credential.insert("modelSettings", models.clone());
        }
    }

    /// What is shown of a server of the member's own.
    fn server(&self, call: &Call, credential: &mut Object, stored: &Stored) {
        let server = Server {
            models: &call.services.site.models,
            stored,
            model: self.model,
            sees: self.listed.sees,
        };
        let ids = server.enabled();
        let names = server.names(&ids);
        if !names.is_empty() {
            let labels = distinct(&ids, &names);
            let changed = names
                .iter()
                .filter(|(id, name)| labels.get(id) != Some(name));
            let changed: Object = changed.map(|(id, name)| (id, name.clone())).collect();
            if !changed.is_empty() {
                credential.insert("originalModelNames", changed);
            }
            credential.insert("modelLabels", labels);
        }
        let url = field(stored, "baseUrl").as_str().unwrap_or_default();
        if let Some(preset) = preset(url) {
            credential.insert("endpointName", preset.name);
        }
        let kept = [
            "baseUrl",
            "apiProtocol",
            "headerNames",
            "maxTokens",
            "contextWindow",
            "cacheCapabilities",
            "maxImagesPerPrompt",
        ];
        for name in kept {
            let value = field(stored, name);
            if !value.is_undefined() {
                credential.insert(name, value.clone());
            }
        }
        if let Some(headers) = field(stored, "headers").as_object() {
            credential.insert("headerNames", headers.keys().collect::<Vec<_>>());
        }
        credential.insert("reasoning", field(stored, "reasoning").is_truthy());
        credential.insert("supportsImages", server.default_sees());
        credential.insert("visionModelIds", server.seeing(&ids));
        if let Some(models) = stored.get("models") {
            credential.insert("modelSettings", models.clone());
        }
        let defaults = server.model_defaults();
        if !defaults.is_empty() {
            credential.insert("modelDefaults", defaults);
        }
        let levels = ids.iter().filter_map(|id| {
            let levels = server.listed_levels(id)?;
            Some((id.as_str(), levels.clone()))
        });
        let levels: Object = levels.collect();
        if !levels.is_empty() {
            credential.insert("modelThinkingLevels", levels);
        }
        credential.insert(
            "thinkingLevels",
            server.levels(self.model.unwrap_or("custom")),
        );
        if enabled(stored).is_some() {
            credential.insert("enabledModelIds", ids);
        }
        if let Some(model) = self.model {
            credential.insert("modelId", model);
        }
    }
}

/// What each connection's secret shows, by the secret's id.
struct Opened {
    details: HashMap<String, Stored>,
    connected: HashMap<String, Timestamp>,
}

impl Opened {
    async fn of(call: &Call, listed: &[Listed]) -> Result<Self, Error> {
        let ids: Vec<&String> = listed.iter().map(|listed| &listed.secret_id).collect();
        let ids: Vec<String> = ids.into_iter().cloned().collect();
        let sql = format!(
            r#"SELECT {SECRET} FROM "secrets" WHERE "id" = ANY($1) AND "userId" = $2 AND "spaceId" IS NULL"#
        );
        let params: [&dyn Param; 2] = [&ids, &call.actor.user_id];
        let rows = if ids.is_empty() {
            Vec::new()
        } else {
            call.db.rows(&sql, &params).await?
        };
        let secrets = rows.iter().map(Secret::read);
        let secrets: Vec<Secret> = secrets.collect::<Result<_, _>>()?;
        let details = secrets
            .iter()
            .map(|secret| secret.details(call, "settings"));
        let details = try_join_all(details).await?;
        let connected = secrets.iter().map(|one| (one.id.clone(), one.created));
        let connected = connected.collect();
        let details = secrets.into_iter().zip(details);
        let details = details.filter_map(|(secret, details)| Some((secret.id, details?)));
        Ok(Self {
            details: details.collect(),
            connected,
        })
    }
}

/// The member's connections, newest first. The one that runs their main model shows that model.
pub async fn list(call: &Call) -> Result<Value, Error> {
    let sql = format!(
        r#"SELECT credential."id", credential."provider", credential."label", credential."secretId",
                credential."supportsImages", preference."modelId", preference."thinkingLevel",
                preference."updatedAt"
            FROM "user_model_credentials" AS credential LEFT JOIN "user_model_preferences" AS preference
                ON preference."credentialId" = credential."id" AND preference."userId" = $2
            WHERE credential."userId" = $2 AND {OWN_ALLOWED}
            ORDER BY credential."updatedAt" DESC, credential."createdAt" DESC, credential."id" DESC"#
    );
    let actor = &call.actor;
    let rows = call
        .db
        .rows(&sql, &[&actor.space_id, &actor.user_id])
        .await?;
    let listed: Vec<Listed> = rows.iter().map(Listed::read).collect::<Result<_, _>>()?;
    let opened = Opened::of(call, &listed).await?;
    let connections = Connections::showing(call, &call.db, &opened.details);
    let main = connections.main(None).await?;

    let mut ranks: Vec<(Timestamp, &str)> = listed
        .iter()
        .filter_map(|one| Some((one.preference.as_ref()?.2, one.id.as_str())))
        .collect();
    ranks.sort_by_key(|rank| Reverse(*rank));
    let shown = listed.iter().map(|one| {
        let mut credential = show(call, one, &opened, main.as_ref());
        let rank = ranks.iter().position(|(_, id)| *id == one.id);
        if let Some(rank) = rank.filter(|_| one.preference.is_some()) {
            credential.insert("preferenceRank", rank as f64);
        }
        Value::from(credential)
    });
    Ok(Value::Array(shown.collect()))
}

fn show(call: &Call, listed: &Listed, opened: &Opened, main: Option<&Main>) -> Object {
    let preference = listed.preference.as_ref();
    let own = preference.and_then(|(model, ..)| model.as_deref());
    let runs = main.filter(|main| {
        let connection = main.connection.as_ref();
        connection.is_some_and(|connection| connection.id == listed.id)
    });
    let mut stored = opened.details.get(&listed.secret_id).cloned();
    let offers = |stored: &Stored, model: &str| {
        enabled(stored).is_none_or(|ids| ids.iter().any(|id| id == model))
    };
    // The connection's own model stays in the list the names and abilities come from.
    if let (Some(stored), Some(own), Some(_)) = (&mut stored, own, runs)
        && !own.is_empty()
        && matches!(kind(stored), SERVER | CLI)
        && !offers(stored, own)
    {
        let mut ids = enabled(stored).unwrap_or_default();
        ids.push(own.to_owned());
        stored.insert("enabledModelIds", ids);
    }
    let shown = Shown {
        listed,
        main: runs.is_some(),
        model: runs.map_or(own, |main| Some(&main.model)),
        thinking: match runs {
            Some(main) => main.thinking.as_deref(),
            None => preference.and_then(|(_, thinking, _)| thinking.as_deref()),
        },
        stored: stored.as_ref(),
        connected: opened.connected.get(&listed.secret_id).copied(),
    };
    let mut credential = shown.credential(call);
    let Some(main) = runs.map(|main| main.model.as_str()) else {
        return credential;
    };
    if own != Some(main) {
        credential.insert("preferenceModelId", own.map(str::to_owned));
    }
    let lacks = stored.is_some_and(|stored| kind(&stored) == SERVER && !offers(&stored, main));
    if lacks && !main.is_empty() {
        credential.insert("displayOnlyModelId", main);
        let ids = enabled(&credential);
        let ids = ids.into_iter().flatten().filter(|id| id != main);
        credential.insert("enabledModelIds", ids.collect::<Vec<_>>());
    }
    credential
}
