//! Sends news of a chat to people's phones. Mirrors `deliverChatNotice` in
//! `packages/adapters/src/runs/lifecycle/run-notifications.ts` and the phones of
//! `packages/adapters/src/notifications/{expo-push,push-token-store}.ts`.

use futures_util::future::join_all;
use rakazo_core::failure::Failure;
use rakazo_core::js::json_text;
use rakazo_core::logging::Level;
use rakazo_core::sealed::digest;
use rakazo_db::query::{Options, Queries, retry_conflicts};
use rakazo_db::value::Timestamp;
use rakazo_images::avatars::drawing::Appearance;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::Device;
use super::device::lock;
use super::expo::{Expo, Said};
use super::portraits::Sender;
use crate::inbox;
use crate::jobs::{self, Job};
use crate::rpc::Services;
use crate::rpc::error::Error;

const TITLE: usize = 100;
const BODY: usize = 180;
/// Apple and Google take 4,096 bytes, of which Expo needs some.
const MOST_BYTES: usize = 3_300;
/// A large Space must not take every connection to the database at once.
const PEOPLE_AT_ONCE: usize = 5;
/// Expo suggests asking after a quarter of an hour what became of a push.
const RECEIPT_AFTER: i64 = 15 * 60_000;

/// News in a chat, which asks nobody to do anything.
pub struct Notice<'a> {
    pub space: &'a str,
    pub thread: &'a str,
    pub bot: &'a str,
    pub message: Option<&'a str>,
    pub group: Option<&'a str>,
    pub title: &'a str,
    pub body: &'a str,
    /// Whose portrait shows; a group has none.
    pub sender: Option<&'a Sender>,
}

/// One phone and what it can draw.
struct Phone {
    token: String,
    /// Whether the app shows the news itself, with the bot's picture, as Android's does.
    draws: bool,
}

/// Who the news is from, with a picture of the size that a phone can draw.
#[derive(Default)]
struct Faces {
    small: Option<Value>,
    large: Option<Value>,
}

/// What a person's phones are told beside the news.
struct Told<'a> {
    faces: &'a Faces,
    badge: Option<i64>,
    sound: bool,
}

fn capped(text: &str, most: usize) -> String {
    if text.chars().nth(most).is_none() {
        return text.to_owned();
    }
    let kept: String = text.chars().take(most - 1).collect();
    kept + "…"
}

impl Notice<'_> {
    /// What opens the chat when the notification is tapped, and who it is from.
    fn data(&self, told: &Told<'_>, phone: &Phone) -> Map<String, Value> {
        // The app draws no more than 96 pixels; Apple's phones and older apps have no such limit.
        let sender = match phone.draws {
            true => &told.faces.small,
            false => &told.faces.large,
        };
        let fields = [
            ("kind", Some("completion".into())),
            ("sender", sender.clone()),
            ("botId", Some(self.bot.into())),
            ("threadId", Some(self.thread.into())),
            ("messageId", self.message.map(Value::from)),
            // Tells this push from another one about the same chat.
            ("deliveryId", Some(Uuid::new_v4().to_string().into())),
            ("spaceId", Some(self.space.into())),
            ("groupId", self.group.map(Value::from)),
        ];
        let given = fields.into_iter();
        let given = given.filter_map(|(name, value)| Some((name.to_owned(), value?)));
        given.collect()
    }

    /// A push that fits, with as much of the text as there is room for.
    fn payload(&self, told: &Told<'_>, phone: &Phone) -> Value {
        let data = self.data(told, phone);
        let title = capped(self.title, TITLE);
        let mut shared = Map::new();
        shared.insert("to".into(), phone.token.as_str().into());
        shared.insert("collapseId".into(), self.thread.into());
        if let Some(badge) = told.badge {
            shared.insert("badge".into(), badge.into());
        }
        let build = |body: String| {
            let (mut push, mut data) = (shared.clone(), data.clone());
            if phone.draws {
                // Without a `tag`, which Expo would make a notification of, that Android then
                // shows blank instead of handing the data to the app.
                data.insert("notificationTitle".into(), title.as_str().into());
                data.insert("notificationBody".into(), body.into());
                if told.sound {
                    data.insert("notificationSound".into(), true.into());
                }
                if let Some(badge) = told.badge {
                    data.insert("notificationBadge".into(), badge.into());
                }
                push.insert("data".into(), data.into());
            } else {
                push.insert("tag".into(), self.thread.into());
                push.insert("title".into(), title.as_str().into());
                push.insert("body".into(), body.into());
                push.insert("data".into(), data.into());
                if told.faces.small.is_some() {
                    push.insert("mutableContent".into(), true.into());
                }
                if told.sound {
                    push.insert("sound".into(), "default".into());
                }
            }
            Value::from(push)
        };
        let mut most = BODY;
        let mut push = build(capped(self.body, most));
        while json_text(&push).len() > MOST_BYTES && most > 1 {
            most /= 2;
            push = build(capped(self.body, most));
        }
        push
    }
}

/// The phones that get a person's notifications, and whether these sound. A phone whose sign-in
/// ended gets none, and one whose sign-in is being replaced waits for the new one.
async fn phones(services: &Services, user: &str) -> Result<(Vec<Phone>, bool), Error> {
    let sql = r#"SELECT phone."ciphertext", phone."presentation", phone."sessionId", own."expiresAt",
            person."notificationSounds"
        FROM "push_registrations" AS phone JOIN "user" AS person ON person."id" = phone."userId"
        LEFT JOIN "session" AS own ON own."id" = phone."sessionId" WHERE phone."userId" = $1"#;
    let system = services.db.system("load an account's notification devices");
    let now = Timestamp::now();
    let (mut phones, mut sounds) = (Vec::new(), false);
    for row in system.rows(sql, &[&user]).await? {
        sounds = row.try_get(4)?;
        let expires: Option<Timestamp> = row.try_get(3)?;
        match expires {
            Some(expires) if expires.0 > now.0 => {
                let sealed = row.try_get(0)?;
                let record = format!("push-token:{user}");
                let presentation: Option<&str> = row.try_get(1)?;
                phones.push(Phone {
                    token: services.sealer.open(sealed, &record).await?,
                    draws: presentation == Some("android_sender"),
                });
            }
            Some(_) => {
                let device = Device {
                    user_id: user,
                    session_id: row.try_get(2)?,
                };
                device.forget(&services.db).await?;
            }
            None => {}
        }
    }
    Ok((phones, sounds))
}

/// Stops sending to a phone that no longer has the app.
async fn remove(services: &Services, user: &str, token: &str) -> Result<(), Error> {
    let system = services
        .db
        .system("remove an account's notification devices");
    retry_conflicts(|| async {
        let tx = system.begin(Options::default()).await?;
        lock(&tx, "push-user", user).await?;
        let sql = r#"DELETE FROM "push_registrations" WHERE "userId" = $1 AND "tokenDigest" = $2"#;
        tx.execute(sql, &[&user, &digest(token)]).await?;
        tx.commit().await?;
        Ok::<_, Error>(())
    })
    .await
}

/// Has a worker ask later whether the push arrived.
async fn check_later(
    services: &Services,
    user: &str,
    token: &str,
    ticket: &str,
) -> Result<(), Error> {
    let payload = [
        ("userId", user.to_owned()),
        ("ticketId", ticket.to_owned()),
        ("tokenDigest", digest(token)),
    ];
    let payload = payload.map(|(name, value)| (name.to_owned(), Value::from(value)));
    let at = Timestamp(Timestamp::now().0 + RECEIPT_AFTER);
    let job = Job {
        attempts: Some(8),
        ..Job::unnamed("push.receipt", payload.into_iter().collect(), at)
    };
    let system = services.db.system("check on a push later");
    let tx = system.begin(Options::default()).await?;
    jobs::enqueue(&tx, job).await?;
    Ok(tx.commit().await?)
}

/// Whether the phone took the push.
async fn send(
    services: &Services,
    notice: &Notice<'_>,
    told: &Told<'_>,
    user: &str,
    phone: &Phone,
) -> Result<bool, Failure> {
    let expo = Expo {
        client: &services.outside.plain,
        log: &services.log,
        token: services.site.expo_token.as_ref(),
    };
    match expo.send(&notice.payload(told, phone)).await? {
        Said::Gone => {
            let removed = remove(services, user, &phone.token).await;
            removed.map_err(Error::into_failure)?;
            Ok(false)
        }
        Said::Taken(ticket) => {
            let ticket = ticket.as_deref().unwrap_or_default();
            if !ticket.is_empty()
                && let Err(error) = check_later(services, user, &phone.token, ticket).await
            {
                let (failure, text) = (error.into_failure(), "expo push receipt enqueue");
                services.log.emit(Level::Error, text, Some(&failure), &[]);
            }
            Ok(true)
        }
    }
}

/// Sends the news to all phones of one person. It fails when no phone took it and one failed; what
/// failed beside a phone that took it is only logged, as trying again would tell that one twice.
async fn reach(
    services: &Services,
    notice: &Notice<'_>,
    faces: &Faces,
    user: &str,
) -> Result<(), Failure> {
    let badge = match inbox::unread(&services.db, user, notice.space).await {
        Ok(badge) => Some(badge),
        Err(error) => {
            let (failure, text) = (error.into_failure(), "unread chat count");
            services.log.emit(Level::Error, text, Some(&failure), &[]);
            None
        }
    };
    let (phones, sound) = phones(services, user).await.map_err(Error::into_failure)?;
    let told = Told {
        faces,
        badge,
        sound,
    };
    let sent = phones
        .iter()
        .map(|phone| send(services, notice, &told, user, phone));
    let sent = join_all(sent).await;
    let taken = sent.iter().any(|sent| matches!(sent, Ok(true)));
    let mut first = None;
    for (phone, sent) in phones.iter().zip(sent) {
        match sent {
            Err(failure) if !taken && first.is_none() => first = Some(failure),
            Err(failure) => {
                let known = [("tokenDigest", digest(&phone.token).into())];
                let text = "push delivery failed";
                services
                    .log
                    .emit(Level::Error, text, Some(&failure), &known);
            }
            Ok(_) => {}
        }
    }
    first.map_or(Ok(()), Err)
}

async fn faces(services: &Services, bot: &Sender) -> Faces {
    let drawn = services.portraits.of(&services.log, bot, Appearance::Light);
    let drawn = drawn.await;
    let small = drawn.as_ref().and_then(|drawn| drawn.small.as_deref());
    let large = drawn.as_ref().and_then(|drawn| drawn.large.as_deref());
    let [small, large] = [small, large.or(small)].map(|avatar| {
        let mut sender = json!({ "botId": bot.id, "name": bot.shown_name() });
        if let (Some(avatar), Some(sender)) = (avatar, sender.as_object_mut()) {
            sender.insert("avatar".into(), avatar.into());
        }
        Some(sender)
    });
    Faces { small, large }
}

/// Sends the news to those of these people who have a phone.
pub async fn deliver(
    services: &Services,
    notice: &Notice<'_>,
    people: &[String],
) -> Result<(), Error> {
    let system = services.db.system("find phones for a notification");
    let sql = r#"SELECT DISTINCT "userId" FROM "push_registrations" WHERE "userId" = ANY($1)"#;
    let reached = system.rows(sql, &[&people]).await?;
    let reached = reached.iter().map(|row| Ok(row.try_get(0)?));
    let reached: Vec<String> = reached.collect::<Result<_, Error>>()?;
    if reached.is_empty() {
        return Ok(());
    }
    let faces = match notice.sender {
        Some(bot) => faces(services, bot).await,
        None => Faces::default(),
    };
    for people in reached.chunks(PEOPLE_AT_ONCE) {
        let sent = people
            .iter()
            .map(|user| reach(services, notice, &faces, user));
        for sent in join_all(sent).await {
            if let Err(failure) = sent {
                let text = "run notification";
                services.log.emit(Level::Error, text, Some(&failure), &[]);
            }
        }
    }
    Ok(())
}
