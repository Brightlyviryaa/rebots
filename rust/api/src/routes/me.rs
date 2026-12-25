//! What an app shows of the person who uses it and of this server, and the preferences they change
//! there. Mirrors `meDto` in `apps/api/src/routes/shared.ts` and `preferences` in `account.ts`.

use std::path::Path;
use std::sync::LazyLock;

use rakazo_contract::value::{Object, Value};
use rakazo_core::failure::Failure;
use rakazo_db::query::{Options, Queries, THREAD_LOCK_TRANSACTION, Transaction};
use rakazo_db::value::{Param, Timestamp};

use super::{given, text};
use crate::auth::admins;
use crate::models::catalog::{canonical, changelog, computer, provider};
use crate::models::deployment::Settings;
use crate::models::{Choice, Connections};
use crate::organizations::lock;
use crate::roster::avatar_set;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};
use crate::threads::{Event, append};
use crate::time_zones;

pub const PROCEDURES: [(&str, Handler); 3] = procedures![
    "me" => me,
    "preferences/update" => update,
    "preferences/adoptTimezone" => adopt_time_zone,
];

/// The choices about chats an account has, by the names of their columns.
const CHAT: [&str; 6] = [
    "composerModelPicker",
    "streamReplies",
    "shortReplies",
    "unifiedInbox",
    "notificationSounds",
    "openLinksWithoutPrompt",
];
/// How many dismissed news an account remembers.
const DISMISSED: usize = 200;
/// Accounts made for people who write from a messaging app have an address here.
const FROM_MESSAGING: &str = "@messaging.invalid";

/// Whether the image that runs everything at once started this server.
static STANDALONE: LazyLock<bool> =
    LazyLock::new(|| Path::new("/run/rakazo-secrets/start").exists());

async fn me(call: Call, _: Value) -> Result<Value, Error> {
    shown(&call).await
}

/// How the person gets to administer this server, if they can.
fn setup(email: &str, verified: bool, listed: bool, admin: bool, configured: bool) -> Value {
    if email.ends_with(FROM_MESSAGING) {
        return Value::Undefined;
    }
    let role = match (admin, !verified && listed, configured) {
        (true, ..) => "admin",
        (_, true, _) => "verify",
        (.., true) => "member",
        _ => "unconfigured",
    };
    let mut setup: Object = [("role", role)].into_iter().collect();
    if !admin && (verified || !listed) {
        setup.insert("needsVerification", !verified);
        setup.insert("standalone", *STANDALONE);
    }
    setup.into()
}

pub(super) async fn shown(call: &Call) -> Result<Value, Error> {
    let (services, actor) = (&call.services, &call.actor);
    let site = &services.site;
    let sql = r#"SELECT "email", "name", "emailVerified", "serverAdmin",
            "deactivatedAt" IS NULL AND NOT "accountTeardownStarted", "timezone", "locale", "botAvatarSet",
            "labs", "createdAt", "dismissedChangelogIds", "trialModelPicker",
            "composerModelPicker", "streamReplies", "shortReplies", "unifiedInbox",
            "notificationSounds", "openLinksWithoutPrompt"
        FROM "user" WHERE "id" = $1"#;
    let row = call.db.first(sql, &[&actor.user_id]).await?;
    let row = row.ok_or_else(|| Failure::new("The account is gone"))?;
    let email: String = row.try_get(0)?;
    let verified: bool = row.try_get(2)?;
    let listed = row.try_get(3)? || site.admins.contains(&email.to_lowercase());
    let admin = verified && listed && row.try_get(4)?;
    let own: Vec<String> = row.try_get(8)?;
    let labs = services.labs.on(&own);
    let mut chat = Object::new();
    for (index, name) in CHAT.into_iter().enumerate() {
        chat.insert(name, row.try_get::<_, Option<bool>>(12 + index)?);
    }
    let mut dismissed: Vec<String> = row.try_get(10)?;
    let hidden = changelog().into_iter().flat_map(|log| &log.hidden).cloned();
    dismissed.extend(hidden);
    let mut seen = std::collections::HashSet::new();
    dismissed.retain(|id| seen.insert(id.clone()));
    let created: Timestamp = row.try_get(9)?;
    let picker: Option<String> = row.try_get(11)?;

    let settings = Settings::load(&call.db).await?;
    let main = Connections::new(call, &call.db).main(None).await?;
    let main = main.filter(|main| main.connection.is_some() || main.organization);
    let models = &site.models;
    let shared = settings.shared(models).is_some();
    let model = match &main {
        Some(main) => Some(Choice::of(&main.provider, &main.model)),
        None => settings.main(models),
    };
    let (provider_id, model_id) = model
        .as_ref()
        .map_or((models.provider.as_str(), models.model.as_str()), |model| {
            (&model.provider, &model.model)
        });
    let as_host =
        main.is_none() && !shared && !settings.names_provider() && models.host_credentials;
    let source = provider(&models.provider).and_then(|known| known.host_credentials.as_ref());
    let source = source.map_or("host", |credentials| credentials.source.as_str());
    let connection = main.as_ref().and_then(|main| main.connection.as_ref());

    let computers = settings.computers(&site.computers.provider);
    let on_host = computer(computers).is_some_and(|known| known.offers_host_computer);
    let host = match settings.computer_host.as_deref() {
        _ if computers == "desktop" => Some("this-mac"),
        Some(host @ ("this-mac" | "docker")) if on_host => Some(host),
        _ => None,
    };
    let configured = admins::any(services).await?;

    let mut me: Object = [
        ("labs", Value::from(labs.clone())),
        ("labsAvailable", services.labs.optional().into()),
        ("ticketBoardEnabled", labs.contains(&"board").into()),
        ("meetingsEnabled", false.into()),
        ("phoneCallsEnabled", site.call_rings.is_some().into()),
        ("navLinks", site.nav_links.clone()),
        ("maxUploadSizeBytes", whole(site.upload_bytes)),
        ("maxAttachmentsPerMessage", site.attachments.into()),
        ("userId", actor.user_id.as_str().into()),
        ("name", text(&row, 1)?),
        ("spaceId", actor.space_id.as_str().into()),
        ("isDeploymentOwner", false.into()),
        ("isAdmin", admin.into()),
        (
            "serverAdminSetup",
            setup(&email, verified, listed, admin, configured),
        ),
        ("email", email.into()),
        (
            "needsModel",
            (!site.scripted && main.is_none() && !models.configured && !shared).into(),
        ),
        ("starterCredits", false.into()),
        (
            "classicModelPicker",
            (site.compares_model_pickers && picker.as_deref() == Some("classic")).into(),
        ),
        ("defaultProvider", canonical(provider_id).into()),
        ("defaultModel", model_id.into()),
        (
            "defaultCredentialId",
            connection.map(|connection| connection.id.as_str()).into(),
        ),
        (
            "hostCredentialProvider",
            as_host.then_some(models.provider.as_str()).into(),
        ),
        ("hostCredentialSource", as_host.then_some(source).into()),
        ("computerHost", host.into()),
        (
            "canChooseHostComputer",
            (site.computers.on_desktop && on_host).into(),
        ),
        ("sandboxProvider", computers.into()),
        ("computerSettingsEnabled", site.computers.in_settings.into()),
        // A shared bot waits for an admin, so a server without one takes none.
        ("templateSharingEnabled", configured.into()),
        ("mcpStdioEnabled", (admin && site.command_servers).into()),
        ("avatarStyle", "organic".into()),
        ("botAvatarSet", avatar_set(row.try_get(7)?).into()),
        ("chatPreferences", chat.into()),
        ("timezone", text(&row, 5)?),
        ("locale", text(&row, 6)?),
        ("billingEnabled", false.into()),
        ("needsSignupSurvey", false.into()),
        ("onboardingWalkthrough", false.into()),
        ("paymentWalletProvider", Value::Null),
        ("accountCreatedAt", created.iso().into()),
        ("dismissedChangelogIds", dismissed.into()),
    ]
    .into_iter()
    .collect();
    if let Some(origin) = &site.inbound_origin {
        me.insert("inboundOrigin", origin.as_str());
    }
    Ok(me.into())
}

fn whole(count: usize) -> Value {
    i64::try_from(count).unwrap_or(i64::MAX).into()
}

fn changed(call: &Call) {
    let scope = format!("preferences:{}", call.actor.user_id);
    call.services.signals.space_changed(&scope, "preferences");
}

/// The columns a save writes together, on the person's own row.
#[derive(Default)]
struct Edits(Vec<(&'static str, Box<dyn Param>)>);

impl Edits {
    fn set(&mut self, column: &'static str, value: impl Param + 'static) {
        self.0.push((column, Box::new(value)));
    }

    async fn write(&self, db: &impl Queries, user_id: &str) -> Result<(), Error> {
        if self.0.is_empty() {
            return Ok(());
        }
        let now = Timestamp::now();
        let mut params: Vec<&dyn Param> = vec![&user_id, &now];
        let mut sql = r#"UPDATE "user" SET "updatedAt" = $2"#.to_owned();
        for (column, value) in &self.0 {
            params.push(&**value);
            sql.push_str(&format!(r#", "{column}" = ${}"#, params.len()));
        }
        sql.push_str(r#" WHERE "id" = $1"#);
        db.execute(&sql, &params).await?;
        Ok(())
    }
}

/// What the input sets whatever is stored.
fn plain(input: &Value) -> Edits {
    let mut edits = Edits::default();
    for name in ["locale", "botAvatarSet"] {
        if let Some(value) = input.at(name).as_str() {
            edits.set(name, value.to_owned());
        }
    }
    let chat = input.at("chatPreferences");
    for name in CHAT {
        match chat.at(name) {
            Value::Bool(on) => edits.set(name, Some(*on)),
            Value::Null => edits.set(name, None::<bool>),
            _ => {}
        }
    }
    edits
}

/// The person's features after they turn one on or off. One that is on for everyone here is not
/// their choice, so it is not saved with their own.
fn toggled(call: &Call, input: &Value, own: &[String]) -> Option<Vec<String>> {
    let toggle = input.at("labToggle");
    let feature = toggle.at("feature").as_str()?;
    let on = toggle.at("enabled").is_truthy() && !call.services.labs.has(feature);
    let mut own = own.to_vec();
    own.retain(|own| own != feature);
    own.extend(on.then(|| feature.to_owned()));
    Some(own)
}

/// The dismissed news with those the input adds; only news this release has.
fn dismissed(input: &Value, mut stored: Vec<String>) -> Option<Vec<String>> {
    let added = input.at("dismissChangelogIds").as_array()?;
    for id in added.iter().filter_map(Value::as_str) {
        let known = changelog().is_some_and(|log| log.known.iter().any(|known| known == id));
        if known && !stored.iter().any(|stored| stored == id) {
            stored.push(id.to_owned());
        }
    }
    let over = stored.len().saturating_sub(DISMISSED);
    Some(stored.split_off(over))
}

/// Saves the lists that depend on what is stored, and `edits` with them.
async fn save_lists(
    call: &Call,
    input: &Value,
    mut edits: Edits,
    with_labs: bool,
) -> Result<(), Error> {
    let user = &call.actor.user_id;
    let tx = call.db.begin(Options::default()).await?;
    let sql = r#"SELECT "labs", "dismissedChangelogIds" FROM "user" WHERE "id" = $1 FOR UPDATE"#;
    let row = tx.first(sql, &[user]).await?.ok_or(Error::Missing)?;
    let labs: Vec<String> = row.try_get(0)?;
    if let Some(labs) = toggled(call, input, &labs).filter(|_| with_labs) {
        edits.set("labs", labs);
    }
    if let Some(dismissed) = dismissed(input, row.try_get(1)?) {
        edits.set("dismissedChangelogIds", dismissed);
    }
    edits.write(&tx, user).await?;
    tx.commit().await?;
    Ok(())
}

async fn update(call: Call, input: Value) -> Result<Value, Error> {
    let user = &call.actor.user_id;
    let mut edits = plain(&input);
    let dismisses = !input.at("dismissChangelogIds").is_undefined();
    let zone = input.at("timezone");
    if !zone.is_undefined() {
        let also = async |tx: &Transaction, labs: &[String]| {
            if let Some(labs) = toggled(&call, &input, labs) {
                edits.set("labs", labs);
            }
            edits.write(tx, user).await
        };
        time_zones::change(&call.services, user, zone.as_str(), also).await?;
        if dismisses {
            save_lists(&call, &input, Edits::default(), false).await?;
        }
    } else if dismisses || !input.at("labToggle").is_undefined() {
        save_lists(&call, &input, edits, true).await?;
    } else {
        edits.write(&call.db, user).await?;
    }
    changed(&call);
    let inbox = input.at("chatPreferences").at("unifiedInbox");
    if !inbox.is_undefined() {
        call.services
            .signals
            .roster_changed(&[] as &[&str], &[user]);
    }
    if let Some(style) = input.at("botAvatarSet").as_str() {
        restyle(&call, style).await?;
    }
    shown(&call).await
}

/// Every bot of the person that has no style of its own follows the new default, in all their
/// Spaces. The default is saved by now: a bot that fails keeps its style until the next save.
async fn restyle(call: &Call, style: &str) -> Result<(), Error> {
    let user = &call.actor.user_id;
    let system = call
        .services
        .db
        .system("restyle the user's own bots in all their spaces");
    let sql = r#"SELECT bot."id", bot."spaceId", thread."id" FROM "bots" AS bot
        JOIN "threads" AS thread ON thread."botId" = bot."id"
        WHERE bot."userId" = $1 AND NOT bot."avatarSetPinned" AND bot."avatarSet" <> $2"#;
    for row in system.rows(sql, &[user, &style]).await? {
        let bot: String = row.try_get(0)?;
        let space: String = row.try_get(1)?;
        match restyle_bot(call, &bot, &space, row.try_get(2)?, style).await {
            // A newer save changed the default again, and restyles the rest.
            Ok(false) => break,
            Ok(true) | Err(Error::Missing) => {}
            Err(error) => {
                let failure = error.into_failure();
                call.services.log.error("bot style restyle", &failure, &[]);
            }
        }
    }
    Ok(())
}

/// Whether the style is still the person's default.
async fn restyle_bot(
    call: &Call,
    bot: &str,
    space: &str,
    thread: &str,
    style: &str,
) -> Result<bool, Error> {
    let services = &call.services;
    let user = call.actor.user_id.as_str();
    let options = Options {
        budget: THREAD_LOCK_TRANSACTION,
        ..Options::default()
    };
    let tx = services.db.tenant(space, user).begin(options).await?;
    lock(&tx, &format!("bot-settings:{bot}")).await?;
    // The person's row comes before the chats: a change of time zone holds it while it moves
    // routines, and a waking routine waits for the chat.
    let sql = r#"SELECT 1 FROM "user" WHERE "id" = $1 AND "botAvatarSet" = $2 FOR SHARE"#;
    if tx.first(sql, &[&user, &style]).await?.is_none() {
        return Ok(false);
    }
    // Everyone who chats with the bot hears of it, in the order in which all lock chats.
    let elevated = tx.elevate("bot.updated fanout to bot threads").await?;
    let sql = r#"SELECT "id" FROM "threads" WHERE "spaceId" = $1
        AND ("id" = $2 OR "botId" = $3 OR "memberBotId" = $3) ORDER BY "id" FOR UPDATE"#;
    let threads = elevated.rows(sql, &[&space, &thread, &bot]).await?;
    elevated.restore().await?;
    let sql = r#"UPDATE "bots" SET "avatarSet" = $2, "updatedAt" = $3
        WHERE "id" = $1 AND NOT "avatarSetPinned" RETURNING "name", "description""#;
    let row = tx.first(sql, &[&bot, &style, &Timestamp::now()]).await?;
    let row = row.ok_or(Error::Missing)?;
    let mut told = Vec::with_capacity(threads.len());
    let elevated = tx.elevate("bot.updated fanout to bot threads").await?;
    for thread in &threads {
        let thread_id: &str = thread.try_get(0)?;
        let payload = [
            ("botId", bot.into()),
            ("name", text(&row, 0)?),
            ("description", text(&row, 1)?),
        ];
        let event = Event {
            space_id: space,
            thread_id,
            bot_id: bot,
            run_id: None,
            kind: "bot.updated",
            payload: payload.into_iter().collect(),
        };
        told.push((thread_id, append(&services.db, &tx, event).await?));
    }
    elevated.restore().await?;
    tx.commit().await?;
    for (thread, seq) in told {
        services.signals.thread_changed(thread, seq);
    }
    Ok(true)
}

/// Takes the zone of the person's device where they have none yet. A choice of theirs at the same
/// time always stays.
async fn adopt_time_zone(call: Call, input: Value) -> Result<Value, Error> {
    let sql = r#"UPDATE "user" SET "timezone" = $2, "updatedAt" = $3
        WHERE "id" = $1 AND "timezone" IS NULL"#;
    let params: [&dyn Param; 3] = [
        &call.actor.user_id,
        &given(&input, "timezone"),
        &Timestamp::now(),
    ];
    if call.db.execute(sql, &params).await? > 0 {
        changed(&call);
    }
    shown(&call).await
}
