//! Accounts at a provider and the tools they give. Mirrors
//! `packages/adapters/src/integrations/connector-accounts.ts`.

use hmac::{Hmac, KeyInit, Mac};
use indexmap::IndexMap;
use rakazo_core::failure::Failure;
use rakazo_core::js::{json_text, trim};
use sha2::Sha256;

use crate::Context;

/// A connection that a member may use.
#[derive(Clone, Debug)]
pub struct Connection {
    pub id: String,
    pub app: String,
    /// The account at the provider, or the app's slug where none is known.
    pub account: Option<String>,
    pub organization: Option<String>,
}

/// What an app can do.
#[derive(Clone, Debug)]
pub struct Tool {
    pub name: String,
    pub description: String,
    pub only_reads: Option<bool>,
    /// Whether it runs others, and is no action of the app's own.
    pub is_batch: bool,
    /// What rules about approval call it.
    pub key: String,
}

impl Tool {
    /// A tool of one account, which every account of the app has under the same name in rules.
    pub fn of_account(mut self, provider: &str, app: &str) -> Self {
        self.key = format!("app-tool/{}", json_text(&[provider, app, &self.name]));
        self
    }
}

/// The accounts of an app that connections name. One that holds only the app's slug cannot say
/// which it means.
pub fn approved<'a>(connections: &'a [Connection], app: &str) -> Vec<(&'a str, &'a Connection)> {
    let mut approved = IndexMap::new();
    for connection in connections
        .iter()
        .filter(|connection| connection.app == app)
    {
        let account = connection.account.as_deref().map(trim);
        let account = account.filter(|account| !account.is_empty() && *account != app);
        if let Some(account) = account {
            approved.entry(account).or_insert(connection);
        }
    }
    approved.into_iter().collect()
}

/// By what a provider knows whose accounts they are. Another one would lose them all.
pub fn actor_id(secret: &str, context: &Context) -> Result<String, Failure> {
    let of = match &context.organization {
        Some(organization) => format!("organization:{organization}"),
        None => format!("{}:{}", context.space, context.user),
    };
    let mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes());
    let mut mac = mac.map_err(|error| Failure::of(&error))?;
    mac.update(of.as_bytes());
    Ok(format!("rkz_{}", hex::encode(mac.finalize().into_bytes())))
}
