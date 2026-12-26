//! Cards on which someone connects an app. Mirrors `packages/core/src/integrations/app-connect.ts`
//! and `featured-connectors.ts` beside it.

use rakazo_connectors::App;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js::{length, one_line, prefix, trim, trim_end};

use super::presets::Preset;
use crate::threads::blocks::kind;

/// Whose app a card is about that does not say so.
const USUAL: &str = "composio";
/// Whose cards are about tool servers offered by name.
pub const PRESETS: &str = "mcp_preset";

/// Every name of the apps that providers call differently, by its key.
const NAMES: [(&str, &str); 10] = [
    ("gmail", "gmail"),
    ("googlemail", "gmail"),
    ("googlecalendar", "google-calendar"),
    ("gcal", "google-calendar"),
    ("googledrive", "google-drive"),
    ("gdrive", "google-drive"),
    ("slack", "slack"),
    ("slackbot", "slack"),
    ("notion", "notion"),
    ("notionso", "notion"),
];

/// A name without what people write differently: its letters and digits only.
pub fn key(name: &str) -> String {
    let name = name.to_lowercase();
    let kept = name.chars().filter(char::is_ascii_alphanumeric);
    kept.collect()
}

/// The app that is meant, where it is one that is offered first.
pub fn featured(name: &str) -> Option<&'static str> {
    let key = key(name);
    let known = NAMES.iter().find(|(name, _)| *name == key);
    known.map(|(_, id)| *id)
}

/// The app that is called so in a list of apps, by its slug and name.
pub fn called<'a, T>(
    apps: &'a [T],
    name: &str,
    names: impl Fn(&'a T) -> (&'a str, &'a str),
) -> Option<&'a T> {
    let name = trim(name).to_lowercase();
    let exact = apps.iter().find(|app| {
        let (slug, title) = names(app);
        slug.to_lowercase() == name || title.to_lowercase() == name
    });
    exact.or_else(|| apps.iter().find(|app| is_same(names(app).0, &name)))
}

/// The same, for whichever provider an app is of. One that is already connected comes first.
pub fn wanted<'a, T>(apps: &'a [T], name: &str, app: impl Fn(&T) -> &App) -> Option<&'a T> {
    let names = |one: &T| {
        let App { slug, name, .. } = app(one);
        (slug.to_lowercase(), name.to_lowercase())
    };
    let name = trim(name).to_lowercase();
    let find = |of: &dyn Fn(&T) -> bool| apps.iter().find(|one| of(one));
    let exact = |one: &T| {
        let (slug, title) = names(one);
        slug == name || title == name
    };
    let same = |one: &T| is_same(&names(one).0, &name);
    let connected = |one: &T| app(one).connected;
    find(&|one| connected(one) && exact(one))
        .or_else(|| find(&|one| connected(one) && same(one)))
        .or_else(|| find(&exact))
        .or_else(|| find(&same))
}

/// The app that a server offered by name leads to, one that is already connected first.
pub fn of_preset<'a, T>(apps: &'a [T], preset: &Preset, app: impl Fn(&T) -> &App) -> Option<&'a T> {
    let names = [preset.id.as_str(), preset.name.as_str()];
    let fits = |one: &&T| {
        let slug = &app(one).slug;
        let mut names = names.iter();
        names.any(|name| key(slug) == key(name) || is_same(slug, name))
    };
    let mut connected = apps.iter().filter(|one| app(one).connected);
    connected.find(fits).or_else(|| apps.iter().find(fits))
}

/// What the apps are for that people are asked to connect first.
const PURPOSES: [(&str, &str); 6] = [
    ("slack", "Search, read, and send messages."),
    ("gmail", "Search, read, draft, and send email."),
    ("googlecalendar", "Search events and schedule meetings."),
    ("notion", "Search and edit pages and databases."),
    ("googledocs", "Draft and edit documents."),
    ("hackernews", "Search stories and discussions."),
];
const MOST_WORDS: usize = 200;

/// The card on which someone connects an app of a provider.
pub fn card(connector: &str, app: &App) -> Object {
    let known = PURPOSES.iter().find(|(slug, _)| is_same(&app.slug, slug));
    let purpose = known.map(|(_, purpose)| (*purpose).to_owned());
    let purpose = purpose.unwrap_or_else(|| {
        let words = one_line(app.description.as_deref().unwrap_or_default());
        match length(&words) > MOST_WORDS {
            true => format!("{}…", trim_end(prefix(&words, MOST_WORDS - 1))),
            false => words,
        }
    });
    let status = match app.connected {
        true => "connected",
        false => "pending",
    };
    Object::from_iter([
        ("kind", Value::from("app_connect")),
        ("connectorId", connector.into()),
        ("provider", app.slug.clone().into()),
        ("name", app.name.clone().into()),
        ("description", purpose.into()),
        ("logo", app.logo.clone().into()),
        ("status", status.into()),
    ])
}

fn is_same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
        || featured(one).is_some_and(|app| featured(other) == Some(app))
}

/// The card as it is once the app is connected, unless it is another app's or already was.
pub fn connected(block: &Value, connector: Option<&str>, provider: &str) -> Option<Value> {
    let text = |name: &str| block.at(name).as_str();
    let connector = connector.unwrap_or(USUAL);
    let is_open = kind(block) == Some("app_connect")
        && text("connectorId").unwrap_or(USUAL) == connector
        && text("status") != Some("connected")
        && text("provider").is_some_and(|own| is_same(own, provider));
    let mut block = block.as_object().filter(|_| is_open)?.clone();
    block.insert("status", "connected");
    Some(block.into())
}
