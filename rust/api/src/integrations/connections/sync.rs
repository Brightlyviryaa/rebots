//! Which of someone's connections follow from what a provider says is signed in. Mirrors
//! `packages/adapters/src/providers/integration/composio/composio-connection-state.ts`.

use std::cmp::Reverse;
use std::collections::HashSet;

use indexmap::IndexSet;
use rakazo_core::js::trim;

use super::Saved;

/// How long someone may still be on the sign-in page of an app: a provider ends one that nobody
/// finished after about ten minutes.
const SIGNING_IN: i64 = 15 * 60 * 1_000;

pub fn key(app: &str) -> String {
    trim(app).to_lowercase()
}

#[derive(Default)]
pub struct Sync<'a> {
    pub connect: Vec<&'a Saved>,
    pub revoke: Vec<&'a Saved>,
}

/// Its account or its sign-in.
fn account(row: &Saved) -> Option<&str> {
    let account = row.account.as_deref();
    account.filter(|account| !account.is_empty())
}

fn works(row: &Saved, accounts: &HashSet<&str>) -> bool {
    account(row).is_some_and(|account| accounts.contains(account))
}

/// The row whose sign-in an app got. Trying again leaves an earlier one that nobody finished, so
/// it is the one whose own account works, or the latest where the accounts are not known.
fn signed_in<'a>(
    rows: &[&'a Saved],
    app: &str,
    accounts: Option<&HashSet<&str>>,
) -> Option<&'a Saved> {
    let open = |row: &&&Saved| key(&row.app) == app && row.status == "pending";
    let mut latest: Vec<&Saved> = rows.iter().filter(open).copied().collect();
    latest.sort_by_key(|row| Reverse(row.updated.0));
    let Some(accounts) = accounts else {
        return latest.first().copied();
    };
    let has_none = |row: &&&Saved| account(row).is_none_or(|account| key(account) == app);
    let mut found = latest.iter().filter(|row| works(row, accounts));
    let found = found.next().or_else(|| latest.iter().find(has_none));
    found.copied()
}

/// `rows` are pending or connected, and `accounts` those that work, where that is known.
pub fn plan<'a>(
    rows: &[&'a Saved],
    apps: &[String],
    now: i64,
    accounts: Option<&[String]>,
) -> Sync<'a> {
    let accounts: Option<HashSet<&str>> =
        accounts.map(|accounts| accounts.iter().map(String::as_str).collect());
    let connected = rows.iter().filter(|row| row.status == "connected");
    let connected: HashSet<String> = connected.map(|row| key(&row.app)).collect();
    let apps: IndexSet<String> = apps.iter().map(|app| key(app)).collect();
    let missing = apps
        .iter()
        .filter(|app| !app.is_empty() && !connected.contains(*app));
    let mut connect: Vec<&Saved> = missing
        .filter_map(|app| signed_in(rows, app, accounts.as_ref()))
        .collect();
    let pending = rows.iter().copied().filter(|row| row.status == "pending");
    // One more whose own sign-in was finished is another account of an app that is connected, left
    // only because its page stopped asking.
    for row in pending.clone() {
        let works = accounts
            .as_ref()
            .is_some_and(|accounts| works(row, accounts));
        if works && !connect.iter().any(|chosen| chosen.id == row.id) {
            connect.push(row);
        }
    }
    let revoke = pending.filter(|row| {
        let is_chosen = connect.iter().any(|chosen| chosen.id == row.id);
        // Revoking it earlier would end a sign-in that someone is in the middle of.
        !is_chosen && now.saturating_sub(row.updated.0) >= SIGNING_IN
    });
    let revoke = revoke.collect();
    Sync { connect, revoke }
}
