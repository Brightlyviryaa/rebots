//! The services that can remember for bots beside their own notes: Supermemory, Serenity, Honcho,
//! Hindsight, Mnemoverse and Caura. Mirrors `packages/adapters/src/providers/memory` and
//! `packages/adapters/src/memory`. It knows nothing of the database.

mod caura;
pub mod form;
mod hindsight;
mod honcho;
mod http;
mod mnemoverse;
mod place;
mod serenity;
mod supermemory;

use futures_util::future::{BoxFuture, FutureExt, ready};
use indexmap::IndexMap;
use rakazo_core::failure::Failure;
use rakazo_core::js::trim;
use rakazo_core::upstream::HttpClient;
use rakazo_mcp::network::Network;

/// Settings or credentials by name, in the order they are kept in.
pub type Values = IndexMap<String, String>;

/// The name of the failure where only the operator of this deployment may let a server be asked.
pub const NEEDS_OPERATOR: &str = "MemoryProviderPrivateEndpointRequiredError";
/// Named by the settings of providers that can be sent new notes.
const INDEXES: &str = "indexNotes";
const TRUST: &str = "endpointTrust";

/// How servers are asked.
pub struct Outside {
    /// Asks an address that is fixed, or that names itself without DNS.
    pub plain: HttpClient,
    /// What asking the servers that members run needs.
    pub network: Network,
}

/// What is saved of a connection that was tried.
#[derive(Debug)]
pub struct Prepared {
    pub settings: Values,
    pub credentials: Values,
}

type Work<'a, T> = BoxFuture<'a, Result<T, Failure>>;

trait Service: Sync {
    /// One line that names a saved connection.
    fn label(&self, settings: &Values) -> String;

    /// Where the credentials go and what they can read there. They stay with it.
    fn target(&self, settings: &Values) -> Result<String, Failure>;

    fn needs_operator(&self, settings: &Values) -> bool;

    /// Notes whether the server is one that everybody can reach, without sending it anything.
    fn classify<'a>(&'a self, settings: Values, _: &'a Outside) -> Work<'a, Values> {
        ready(Ok(settings)).boxed()
    }

    /// Tries a connection and says what to save of it.
    fn prepare<'a>(
        &'a self,
        settings: &'a Values,
        credentials: &'a Values,
        outside: &'a Outside,
    ) -> Work<'a, Prepared>;

    /// Credentials as they were kept before all of them had names.
    fn unnamed(&self, _: &str) -> Option<Values> {
        None
    }
}

/// One of the services, by the id it is saved under.
#[derive(Clone, Copy)]
pub struct Provider {
    id: &'static str,
    service: &'static dyn Service,
}

const PROVIDERS: [Provider; 6] = [
    Provider::new("supermemory", &supermemory::Supermemory),
    Provider::new("serenity", &serenity::Serenity),
    Provider::new("honcho", &honcho::Honcho),
    Provider::new("hindsight", &hindsight::Hindsight),
    Provider::new("mnemoverse", &mnemoverse::Mnemoverse),
    Provider::new("caura", &caura::Caura),
];

impl Provider {
    const fn new(id: &'static str, service: &'static dyn Service) -> Self {
        Self { id, service }
    }

    pub fn find(id: &str) -> Option<Self> {
        PROVIDERS.into_iter().find(|provider| provider.id == id)
    }

    /// As [`Self::find`], where there has to be one.
    pub fn named(id: &str) -> Result<Self, Failure> {
        Self::find(id).ok_or_else(|| Failure::new(format!("Unknown memory provider \"{id}\".")))
    }

    pub fn label(self, settings: &Values) -> String {
        self.service.label(settings)
    }

    pub fn target(self, settings: &Values) -> Result<String, Failure> {
        self.service.target(settings)
    }

    /// Whether only the operator of this deployment may let this server be asked.
    pub fn needs_operator(self, settings: &Values) -> bool {
        self.service.needs_operator(settings)
    }

    /// Refuses settings that its form would not send. Secrets and settings that no field names are
    /// left to the service.
    pub fn check(self, settings: &Values) -> Result<(), Failure> {
        form::check(self.id, settings)
    }

    /// The saved settings that an edit keeps because no field holds them.
    pub fn kept(self, settings: &Values) -> Values {
        let kept = form::kept(self.id).iter();
        let kept = kept.filter_map(|key| Some((key.clone(), settings.get(key)?.clone())));
        kept.collect()
    }

    pub async fn classify(self, settings: Values, outside: &Outside) -> Result<Values, Failure> {
        self.service.classify(settings, outside).await
    }

    pub async fn prepare(
        self,
        settings: &Values,
        credentials: &Values,
        outside: &Outside,
    ) -> Result<Prepared, Failure> {
        let prepared = self.service.prepare(settings, credentials, outside);
        let mut prepared = prepared.await?;
        let indexes = settings.get(INDEXES).is_some_and(|value| value == "true");
        if indexes && form::has(self.id, INDEXES) {
            prepared.settings.insert(INDEXES.into(), "true".into());
        }
        Ok(prepared)
    }

    pub fn unnamed_credentials(self, text: &str) -> Option<Values> {
        self.service.unnamed(text)
    }
}

/// A value without the space around it, empty where there is none.
fn trimmed<'a>(values: &'a Values, name: &str) -> &'a str {
    values
        .get(name)
        .map(|value| trim(value))
        .unwrap_or_default()
}

fn required<'a>(values: &'a Values, name: &str) -> Result<&'a str, Failure> {
    match trimmed(values, name) {
        "" => Err(Failure::new(format!("{name} is required"))),
        value => Ok(value),
    }
}

fn is(values: &Values, name: &str, value: &str) -> bool {
    values.get(name).is_some_and(|own| own == value)
}

/// The settings that have a value, in this order.
fn values<const N: usize>(given: [(&str, Option<&str>); N]) -> Values {
    let given = given.into_iter();
    let given = given.filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())));
    given.collect()
}
