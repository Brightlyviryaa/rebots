//! What all providers have in common, and what only some can do.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_mcp::network::Network;

use crate::accounts::{Connection, Tool};
use crate::composio::Composio;
use crate::digitalocean::DigitalOcean;
use crate::pipedream::Pipedream;
use crate::reading::key;
use crate::{App, Context};

/// A sign-in that was begun.
#[derive(Clone, Debug)]
pub struct Begun {
    /// Where to sign in. Nothing where the app is connected already.
    pub address: Option<String>,
    /// By which the provider knows the sign-in: its account, or only the app.
    pub state: String,
    pub needs_completion: bool,
    pub expires_at: Option<String>,
}

impl Begun {
    /// Whether someone still has to do something before the app is connected.
    pub fn is_pending(&self) -> bool {
        self.needs_completion || self.address.as_ref().is_some_and(|url| !url.is_empty())
    }

    /// An app that needs no page to sign in at.
    pub(crate) fn now(state: &str) -> Self {
        Self {
            address: None,
            state: state.to_owned(),
            needs_completion: false,
            expires_at: None,
        }
    }
}

/// Why an account may still be there.
pub struct Unrevoked {
    pub failure: Failure,
    /// Whether nothing was asked to be deleted yet.
    pub is_untouched: bool,
}

impl Unrevoked {
    pub(crate) fn untouched(failure: Failure) -> Self {
        Self {
            failure,
            is_untouched: true,
        }
    }

    pub(crate) fn begun(failure: Failure) -> Self {
        Self {
            failure,
            is_untouched: false,
        }
    }
}

/// The accounts that can be asked whose mailbox they are.
pub enum Identities {
    None,
    Every,
    Of(HashSet<String>),
}

/// The apps whose name or slug holds what is looked for.
pub fn matching(apps: impl IntoIterator<Item = App>, query: &str) -> Vec<App> {
    let wanted = trim(query).to_lowercase();
    let holds = |text: &str| text.to_lowercase().contains(&wanted);
    let apps = apps.into_iter();
    apps.filter(|app| wanted.is_empty() || holds(&app.name) || holds(&app.slug))
        .collect()
}

#[derive(Clone)]
pub enum Provider {
    Composio(Arc<Composio>),
    Pipedream(Arc<Pipedream>),
    DigitalOcean(Arc<DigitalOcean>),
}

impl Provider {
    /// Reads the list of all apps before anyone asks for it.
    pub async fn warm(&self) -> Result<(), Failure> {
        match self {
            Self::Composio(it) => it.warm().await,
            Self::Pipedream(it) => it.warm().await,
            Self::DigitalOcean(it) => it.warm().await,
        }
    }

    /// The apps that can be connected, and which of them are.
    pub async fn catalog(&self, context: &Context, query: &str) -> Result<Vec<App>, Failure> {
        match self {
            Self::Composio(it) => it.catalog(context, query).await,
            Self::Pipedream(it) => it.catalog(context, query).await,
            Self::DigitalOcean(it) => it.catalog(context, query).await,
        }
    }

    /// The accounts that work, where the provider can say.
    pub async fn connected(&self, context: &Context) -> Result<Option<Vec<String>>, Failure> {
        match self {
            Self::Composio(it) => it.connected(context).await.map(Some),
            Self::Pipedream(it) => it.connected(context).await,
            Self::DigitalOcean(it) => it.connected(context).await.map(Some),
        }
    }

    /// The accounts that need a new sign-in, where the provider can say.
    pub async fn ended(&self, context: &Context) -> Result<Option<Vec<String>>, Failure> {
        match self {
            Self::Composio(it) => it.ended(context).await.map(Some),
            Self::Pipedream(_) | Self::DigitalOcean(_) => Ok(None),
        }
    }

    /// What an app can do with these connections.
    pub async fn tools(
        &self,
        context: &Context,
        app: &str,
        connections: &[Connection],
        network: &Network,
    ) -> Result<Vec<Tool>, Failure> {
        match self {
            Self::Composio(it) => it.tools(context, app).await,
            Self::Pipedream(it) => it.tools(context, app, connections, network).await,
            Self::DigitalOcean(it) => it.tools(context, app).await,
        }
    }

    /// Begins a sign-in that ends at the address `back`.
    pub async fn begin(&self, context: &Context, app: &str, back: &str) -> Result<Begun, Failure> {
        match self {
            Self::Composio(it) => it.begin(context, app, back).await,
            Self::Pipedream(it) => it.begin(context, app, back).await,
            Self::DigitalOcean(it) => it.begin(context, app).await,
        }
    }

    pub async fn is_ready(&self, context: &Context, app: &str) -> Result<bool, Failure> {
        match self {
            Self::Composio(it) => it.is_ready(context, app).await,
            Self::Pipedream(it) => it.is_ready(context, app).await,
            Self::DigitalOcean(it) => it.is_ready(context, app).await,
        }
    }

    pub async fn revoke(&self, context: &Context, account: &str) -> Result<(), Unrevoked> {
        match self {
            Self::Composio(it) => it.revoke(context, account).await,
            Self::Pipedream(it) => it.revoke(context, account).await,
            Self::DigitalOcean(it) => it.revoke(context, account).await,
        }
    }

    /// Which account a sign-in made, unless it is one of those that are known.
    pub async fn account(
        &self,
        context: &Context,
        app: &str,
        current: Option<&str>,
        known: &[String],
    ) -> Result<Option<String>, Failure> {
        let current = current.map(trim).filter(|current| !current.is_empty());
        match self {
            Self::Composio(it) => it.account(context, app, current, known).await,
            Self::Pipedream(it) => it.account(context, app, current, known).await,
            Self::DigitalOcean(it) => it.account(context, app, current, known).await,
        }
    }

    /// Whether a sign-in can be ended by what it was begun as.
    pub fn cancels(&self) -> bool {
        matches!(self, Self::Composio(_))
    }

    pub async fn cancel(&self, context: &Context, request: &str) -> Result<(), Failure> {
        match self {
            Self::Composio(it) => it.cancel(context, request).await,
            Self::Pipedream(_) | Self::DigitalOcean(_) => Ok(()),
        }
    }

    /// Whether accounts can be ended that nothing refers to.
    pub fn sweeps(&self) -> bool {
        !matches!(self, Self::Composio(_))
    }

    /// Ends the accounts of an app but for those to keep.
    pub async fn sweep(
        &self,
        context: &Context,
        app: &str,
        kept: &[String],
    ) -> Result<(), Failure> {
        match self {
            Self::Composio(_) => Ok(()),
            Self::Pipedream(it) => it.sweep(context, app, kept).await,
            Self::DigitalOcean(it) => it.sweep(context, app, kept).await,
        }
    }

    /// Whether a sign-in is only known by the accounts that were there before it.
    pub fn is_hosted(&self) -> bool {
        matches!(self, Self::Pipedream(_))
    }

    /// The accounts of an app, whether they work or not.
    pub async fn accounts(&self, context: &Context, app: &str) -> Result<Vec<String>, Failure> {
        match self {
            Self::Pipedream(it) => it.accounts_of(context, app).await,
            Self::Composio(_) | Self::DigitalOcean(_) => Ok(Vec::new()),
        }
    }

    /// How long a sign-in could take that was begun before its end was written down.
    pub fn legacy_sign_in(&self) -> Option<Duration> {
        let hours = Duration::from_secs(4 * 60 * 60);
        self.is_hosted().then_some(hours)
    }

    /// Finds out which accounts of an app can be told apart by their mailbox.
    pub async fn identities(&self, context: &Context, app: &str) -> Result<Identities, Failure> {
        if key(app) != "gmail" {
            return Ok(Identities::None);
        }
        match self {
            Self::Composio(it) => it.mailboxes(context, app).await.map(Identities::Of),
            Self::Pipedream(_) => Ok(Identities::Every),
            Self::DigitalOcean(_) => Ok(Identities::None),
        }
    }

    /// Whose mailbox an account is, where that can be known.
    pub async fn identity(
        &self,
        context: &Context,
        identities: &Identities,
        account: &str,
    ) -> Result<Option<String>, Failure> {
        let is_known = match identities {
            Identities::None => false,
            Identities::Every => true,
            Identities::Of(accounts) => accounts.contains(account),
        };
        match self {
            Self::Composio(it) if is_known => it.mailbox(context, account).await,
            Self::Pipedream(it) if is_known => it.mailbox(context, account).await,
            _ => Ok(None),
        }
    }
}
