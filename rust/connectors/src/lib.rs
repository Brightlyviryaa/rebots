//! The services through which people connect apps: Composio, Pipedream and DigitalOcean. Mirrors
//! `packages/adapters/src/providers/integration`. It knows nothing of the database.

mod accounts;
pub mod composio;
pub mod digitalocean;
pub mod hidden;
mod http;
mod kept;
pub mod pipedream;
mod provider;
mod reading;

pub use accounts::{Connection, Tool};
pub use provider::{Begun, Identities, Provider, Unrevoked, matching};

use tokio::time::Instant;

/// The name of the failure where a provider has no sign-in for an app that this server could use.
pub const NO_SIGN_IN: &str = "ConnectorAuthUnavailableError";

/// Whose accounts are meant, and until when an answer is waited for.
#[derive(Clone, Debug)]
pub struct Context {
    pub space: String,
    pub user: String,
    /// The organization that owns the accounts in place of the person.
    pub organization: Option<String>,
    pub until: Option<Instant>,
}

/// An app that can be connected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub logo: Option<String>,
    pub connected: bool,
    /// Whether it works without an account.
    pub no_auth: bool,
}
