//! The database: connections, the scope each statement runs in, and encrypted user content.

pub mod columns;
pub mod content;
pub mod error;
pub mod lease;
pub mod outage;
mod pool;
pub mod query;
pub mod row_id;
pub mod scope;
pub mod settings;
pub mod startup;
pub mod text;
mod tls;
pub mod value;

pub use tokio_postgres::{Error as RowError, Row};

use std::sync::Arc;
use std::time::Duration;

use rakazo_core::logging::Logger;
use rakazo_core::secrets;

use content::Vault;
use content::keys::KeyRing;
use content::provider::{KeyProvider, LocalKeyProvider, Unconfigured};
use pool::{Pool, Shape};
use query::Scoped;
use scope::Scope;
use settings::Settings;

const POOL_SIZE: usize = 4;
const KEY_POOL_SIZE: usize = 2;

/// How a process uses the database.
#[derive(Default)]
pub struct Options {
    pub pool_size: Option<usize>,
    /// Close a connection nobody used for this long. Without it they stay open.
    pub idle: Option<Duration>,
    pub application_name: Option<String>,
    /// Wraps the keys of Spaces. Without it, the master keys from the environment do.
    pub key_provider: Option<Arc<dyn KeyProvider>>,
    /// Encrypt new content. Without it, `CONTENT_ENCRYPTION` says.
    pub encrypt: Option<bool>,
    /// Told after every statement that went through.
    pub on_success: Option<Arc<dyn Fn() + Send + Sync>>,
}

#[derive(Clone)]
pub struct Database {
    pool: Arc<Pool>,
    keys: Arc<Pool>,
    vault: Vault,
}

impl Database {
    /// Nothing connects until the first statement.
    pub fn new(
        url: &str,
        env: &dyn Fn(&str) -> Option<String>,
        options: Options,
        log: &Logger,
    ) -> Result<Self, String> {
        let encrypt = match options.encrypt {
            Some(encrypt) => encrypt,
            None => secrets::content_encryption(env)?,
        };
        // Without the configured key manager, new keys would quietly be wrapped by master keys held
        // on this host.
        let named = env("MASTER_KEY_PROVIDER").unwrap_or_default();
        let provider: Arc<dyn KeyProvider> = match options.key_provider {
            Some(provider) => provider,
            None if !matches!(named.trim(), "" | "local") => {
                return Err("MASTER_KEY_PROVIDER names a key manager that was not set up".into());
            }
            None => match LocalKeyProvider::from_env(env) {
                Ok(provider) => Arc::new(provider),
                Err(reason) => Arc::new(Unconfigured(reason)),
            },
        };
        let settings = Settings::parse(url, env)?;
        let tls = tls::connector(settings.tls.as_ref(), env)?;
        let open = |shape: Shape, on_success| {
            Pool::new(
                settings.config.clone(),
                tls.clone(),
                settings.bypass.clone(),
                shape,
                log.clone(),
                on_success,
            )
        };
        let name = options.application_name;
        let keys = open(
            Shape {
                name: name.as_ref().map(|name| format!("{name}-keys")),
                size: KEY_POOL_SIZE,
                idle: options.idle,
                detailed: true,
            },
            None,
        )?;
        let main = Shape {
            name,
            size: options.pool_size.unwrap_or(POOL_SIZE),
            idle: options.idle,
            detailed: false,
        };
        let lookups = Scoped {
            pool: keys.clone(),
            scope: Arc::new(Scope::system(
                "look up content keys and the Spaces they belong to",
            )),
        };
        Ok(Self {
            pool: open(main, options.on_success)?,
            keys,
            vault: Vault::new(KeyRing::new(provider, lookups, encrypt), log.clone()),
        })
    }

    pub fn scoped(&self, scope: Scope) -> Scoped {
        Scoped {
            pool: self.pool.clone(),
            scope: Arc::new(scope),
        }
    }

    /// The rows of one Space and, where a user owns them, of that user.
    pub fn tenant(&self, space_id: impl Into<String>, user_id: impl Into<String>) -> Scoped {
        self.scoped(Scope::tenant(space_id, user_id))
    }

    /// Every row. Each use is an audited bypass of row-level security, so it says why.
    pub fn system(&self, reason: &'static str) -> Scoped {
        self.scoped(Scope::system(reason))
    }

    pub fn vault(&self) -> &Vault {
        &self.vault
    }

    /// Closes idle connections now and the rest as they come back. New statements are refused.
    pub fn close(&self) {
        self.pool.close();
        self.keys.close();
    }
}
