//! The models that make a member's pictures and videos. Mirrors
//! `packages/adapters/src/media/{media-model-choices,media-sources}.ts` and
//! `providers/media/openrouter/openrouter-media-models.ts` there.

use std::time::Duration;

use rakazo_contract::value::{Object, Value};
use rakazo_core::body::empty;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::js::length;
use rakazo_db::query::Queries;
use rakazo_db::value::Param;
use tokio::sync::Mutex;
use tokio::time::{Instant, timeout};

use super::catalog::{Media, MediaList, MediaModel, provider, providers};
use super::outside::{Asker, ask, json, request};
use super::roles::{Patch, Place, Wanted, update};
use super::{Choice, OWN_ALLOWED, Role, role_in};
use crate::auth::session::Actor;
use crate::rpc::error::Error;
use crate::rpc::{Call, Services};
use crate::spaces::overrides::{Holder, Setting};

/// Marks that a member wants no model of its own for the purpose.
const NONE: &str = "none";
const HOUR: Duration = Duration::from_secs(60 * 60);
const LIMIT: Duration = Duration::from_secs(10);
const LIST_BYTES: usize = 2_000_000;
/// How long the videos are that bots make, in seconds.
const SECONDS: f64 = 4.0;
const ID_LENGTH: usize = 200;

/// The lists that are the same for everyone, each kept for an hour. One that failed is not, so the
/// next reader asks again.
#[derive(Default)]
pub struct Lists {
    image: Mutex<Option<(Instant, Vec<MediaModel>)>>,
    video: Mutex<Option<(Instant, Vec<MediaModel>)>>,
}

impl Lists {
    /// One reader asks for all that wait, and none waits longer than asking may take.
    async fn read(&self, call: &Call, purpose: Purpose) -> Result<Vec<MediaModel>, Failure> {
        let kept = match purpose {
            Purpose::Image => &self.image,
            Purpose::Video => &self.video,
        };
        let read = async {
            let mut kept = kept.lock().await;
            let fresh = kept.as_ref().filter(|(at, _)| at.elapsed() < HOUR);
            if let Some((_, models)) = fresh {
                return Ok(models.clone());
            }
            let models = public_list(&Asker::of(call), purpose).await?;
            *kept = Some((Instant::now(), models.clone()));
            Ok(models)
        };
        let late = |error| Err(Failure::of(&error));
        timeout(LIMIT, read).await.unwrap_or_else(late)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Image,
    Video,
}

impl Purpose {
    pub fn named(name: &str) -> Option<Self> {
        let all = [Self::Image, Self::Video];
        all.into_iter().find(|purpose| purpose.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
        }
    }

    fn list(self, media: &'static Media) -> Option<&'static MediaList> {
        match self {
            Self::Image => media.images.as_ref(),
            Self::Video => media.video.as_ref(),
        }
    }

    /// The model, if the entry of a public list makes such media from words alone.
    fn read(self, entry: &Value) -> Option<MediaModel> {
        let id = entry.at("id").as_str().filter(|id| is_model_id(id))?;
        let label = entry.at("name").as_str();
        let label = label.filter(|name| (1..=ID_LENGTH).contains(&length(name)))?;
        let makes = match self {
            Self::Image => {
                let kinds = |name: &str| {
                    let kinds = entry.at("architecture").at(name).as_array()?;
                    let kinds = kinds.iter().map(Value::as_str);
                    kinds.collect::<Option<Vec<&str>>>()
                };
                kinds("input_modalities")?.contains(&"text")
                    && kinds("output_modalities")?.contains(&"image")
            }
            Self::Video => {
                let lengths = entry.at("supported_durations").as_array()?.iter();
                let lengths = lengths.map(Value::as_number);
                lengths.collect::<Option<Vec<f64>>>()?.contains(&SECONDS)
            }
        };
        makes.then(|| MediaModel {
            id: id.into(),
            label: label.into(),
        })
    }
}

fn is_model_id(id: &str) -> bool {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || b"_.:/@+-".contains(&byte);
    (1..=ID_LENGTH).contains(&id.len()) && id.bytes().all(plain)
}

/// A member's connection to a provider that makes media.
struct Connection {
    id: String,
    provider: String,
    label: String,
    media: &'static Media,
}

/// All of them that may be used here, the newest first.
async fn connections(call: &Call) -> Result<Vec<Connection>, Error> {
    let models = &call.services.site.models;
    let makes = providers().filter(|(id, known)| known.media.is_some() && models.allows(id));
    let makes: Vec<String> = makes.map(|(id, _)| id.to_owned()).collect();
    let sql = format!(
        r#"SELECT "id", "provider", "label" FROM "user_model_credentials"
        WHERE "userId" = $2 AND "provider" = ANY($3) AND {OWN_ALLOWED}
        ORDER BY "updatedAt" DESC, "createdAt" DESC, "id" DESC"#
    );
    let Actor { space_id, user_id } = &call.actor;
    let params: [&dyn Param; 3] = [space_id, user_id, &makes];
    let mut connections = Vec::new();
    for row in call.db.rows(&sql, &params).await? {
        let of: String = row.try_get(1)?;
        let media = provider(&of).and_then(|known| known.media.as_ref());
        if let Some(media) = media {
            connections.push(Connection {
                id: row.try_get(0)?,
                provider: of,
                label: row.try_get(2)?,
                media,
            });
        }
    }
    Ok(connections)
}

async fn public_list(asker: &Asker, purpose: Purpose) -> Result<Vec<MediaModel>, Failure> {
    let kind = match purpose {
        Purpose::Image => "images",
        Purpose::Video => "videos",
    };
    let url = format!("https://openrouter.ai/api/v1/{kind}/models");
    let request = request(&url, http::HeaderMap::new(), empty())?;
    let client = &asker.services.outside.plain;
    let answer = ask(asker, client, request, LIMIT, LIST_BYTES).await?;
    if !answer.status.is_success() {
        let status = answer.status.as_u16();
        return Err(Failure::new(format!(
            "Media model catalog answered {status}"
        )));
    }
    let body = json(&answer.body?);
    let list = body.as_ref().and_then(|body| body.at("data").as_array());
    let list = list.ok_or_else(|| Failure::new("The media model catalog is no list"))?;
    Ok(list
        .iter()
        .filter_map(|entry| purpose.read(entry))
        .collect())
}

/// The models a connection offers, its default first where the list leaves it out, and whether
/// the list could be read.
async fn offered(call: &Call, purpose: Purpose, list: &MediaList) -> (Vec<MediaModel>, bool) {
    let listed = match &list.models {
        Some(models) => Some(models.clone()),
        None => {
            let label = format!("read the {} model catalog", purpose.name());
            let Services { outside, log, .. } = &*call.services;
            let read = outside.media.read(call, purpose);
            log.best_effort(&label, read).await
        }
    };
    let readable = listed.is_some();
    let mut models = listed.unwrap_or_default();
    if models.iter().all(|model| model.id != list.default.id) {
        models.insert(0, list.default.clone());
    }
    (models, readable)
}

/// Where the main model makes pictures itself: the connection it runs on.
fn of_main<'a>(
    purpose: Purpose,
    connections: &'a [Connection],
    main: Option<&Choice>,
) -> Option<&'a Connection> {
    let main = main.filter(|main| purpose == Purpose::Image && !main.model.is_empty())?;
    let connection = connections
        .iter()
        .find(|connection| match &main.credential {
            Some(id) => connection.id == *id,
            None => connection.provider == main.provider,
        })?;
    let makes = connection.media.main_models.contains(&main.model);
    (makes && purpose.list(connection.media).is_some()).then_some(connection)
}

async fn view_of(
    call: &Call,
    purpose: Purpose,
    connections: &[Connection],
    chosen: Option<Choice>,
    main: Option<&Choice>,
) -> Value {
    let option = |connection: &Connection, id: &str, label: &str| -> Value {
        let option = [
            ("credentialId", connection.id.as_str()),
            ("modelId", id),
            ("label", label),
            ("provider", &connection.provider),
            ("connectionLabel", &connection.label),
        ];
        Object::from_iter(option).into()
    };
    let making = connections.iter().filter_map(|connection| {
        let list = purpose.list(connection.media)?;
        Some((connection, list))
    });
    let lists = making.map(|(connection, list)| async move {
        let (models, _) = offered(call, purpose, list).await;
        (connection, models)
    });
    let lists = futures_util::future::join_all(lists).await;
    let mut options = Vec::new();
    let has = |connection: &str, model: &str| {
        let of = lists.iter().filter(|(of, _)| of.id == connection);
        of.flat_map(|(_, models)| models).any(|of| of.id == model)
    };
    for (connection, models) in &lists {
        let models = models.iter();
        options.extend(models.map(|model| option(connection, &model.id, &model.label)));
    }
    let from_main = of_main(purpose, connections, main);
    let disabled = chosen.as_ref().is_some_and(|it| it.provider == NONE);
    let selected = if disabled || chosen.is_none() && from_main.is_some() {
        None
    } else {
        let pinned = chosen.as_ref().and_then(|chosen| {
            let id = chosen.credential.as_ref()?;
            let connection = connections.iter().find(|of| of.id == *id)?;
            purpose.list(connection.media)?;
            Some((connection, chosen.model.as_str()))
        });
        let main = from_main
            .zip(main)
            .map(|(of, main)| (of, main.model.as_str()));
        pinned.or(main).or_else(|| {
            let mut making = connections.iter();
            making.find_map(|of| Some((of, purpose.list(of.media)?.default.id.as_str())))
        })
    };
    // One that a list no longer has stays in view, as bots still use it.
    if let Some((connection, model)) = selected
        && !has(&connection.id, model)
    {
        options.insert(0, option(connection, model, model));
    }
    let selected = selected.map(|(connection, model)| {
        Object::from_iter([("credentialId", connection.id.as_str()), ("modelId", model)])
    });
    let mut view = Object::from_iter([
        ("options", Value::Array(options)),
        ("selected", selected.map_or(Value::Null, Value::from)),
    ]);
    if from_main.is_some() {
        view.insert("usesMainModel", true);
    }
    view.into()
}

/// The models that can make a member's pictures and videos, and those that do.
pub async fn view(call: &Call, asked: Option<Holder>) -> Result<Value, Error> {
    let (db, actor) = (&call.db, &call.actor);
    let holder = Holder::in_use(db, actor, Setting::Models, asked).await?;
    let connections = connections(call).await?;
    let picked = |purpose| async move {
        let role: Role = role_in(db, actor, purpose, holder, false).await?;
        Ok::<_, Error>(role.primary)
    };
    let sql = r#"SELECT 1 FROM "space_members" WHERE "spaceId" = $1 AND "userId" = $2
        AND "organizationModelConnectionId" <> '' AND "organizationModelProvider" <> ''
        AND "organizationModelId" <> ''"#;
    let params: [&dyn Param; 2] = [&actor.space_id, &actor.user_id];
    // An organization's main model makes none here.
    let replaced = holder == Holder::Space && db.first(sql, &params).await?.is_some();
    let main = picked("main").await?.filter(|_| !replaced);
    let (image, video) = (picked("image").await?, picked("video").await?);
    let (image, video) = tokio::join!(
        view_of(call, Purpose::Image, &connections, image, main.as_ref()),
        view_of(call, Purpose::Video, &connections, video, main.as_ref()),
    );
    Ok(Object::from_iter([("image", image), ("video", video)]).into())
}

/// Saves the model that makes a member's pictures or videos, or that none of its own does.
pub async fn set(
    call: &Call,
    place: Place,
    purpose: Purpose,
    chosen: Option<(&str, &str)>,
) -> Result<(), Error> {
    let choice = match chosen {
        None => Choice::of(NONE, NONE),
        Some((id, model)) => {
            let unavailable = || {
                let message = "This model is not available on that connection.";
                let refused = ClientError::new(Kind::BadRequest, message);
                Error::from(refused.with_code("media_model_unavailable"))
            };
            let all = connections(call).await?;
            let connection = all.into_iter().find(|of| of.id == id);
            let making = connection.and_then(|of| Some((purpose.list(of.media)?, of)));
            let (list, connection) = making.ok_or_else(unavailable)?;
            let (models, readable) = offered(call, purpose, list).await;
            // While a list cannot be read, one from an earlier list is believed.
            let known = if readable {
                models.iter().any(|of| of.id == model)
            } else {
                is_model_id(model)
            };
            if !known {
                return Err(unavailable());
            }
            let mut choice = Choice::of(&connection.provider, model);
            choice.credential = Some(connection.id);
            choice
        }
    };
    let patch = Patch {
        primary: Some(Some(Wanted::new(choice))),
        backups: Some(Vec::new()),
        replaced: None,
    };
    update(call, place, purpose.name(), &patch).await?;
    Ok(())
}
