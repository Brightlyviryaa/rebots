//! Who a database operation runs for. Mirrors `database/row-security.ts`.

use std::fmt;

use aws_lc_rs::hmac;
use rakazo_core::secrets::Secret;

/// The rows a statement can reach. Row-level security policies read the matching `app.*` settings
/// on the connection that runs it. TypeScript keeps this in the background and logs work that has
/// none; here no statement can be written without one.
#[derive(Clone, PartialEq, Eq)]
pub enum Scope {
    /// Rows of one Space and, where a user owns them, of that user.
    Tenant { space_id: String, user_id: String },
    /// Every row, for work that legitimately spans tenants: job dispatch, reconcilers, webhooks
    /// before they know their tenant. Each use is an audited bypass, so it says why.
    System { reason: &'static str },
}

impl Scope {
    pub fn tenant(space_id: impl Into<String>, user_id: impl Into<String>) -> Self {
        Self::Tenant {
            space_id: space_id.into(),
            user_id: user_id.into(),
        }
    }

    pub fn system(reason: &'static str) -> Self {
        Self::System { reason }
    }
}

impl fmt::Debug for Scope {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tenant { .. } => formatter.write_str("Tenant"),
            Self::System { reason } => write!(formatter, "System({reason})"),
        }
    }
}

/// Proves a system scope to the database. The policies honour `app.rls_bypass` only beside this
/// key, whose digest the migration step stores where the runtime role cannot read it, so SQL that
/// runs for a tenant cannot turn the bypass on itself. Derived from the runtime login's password,
/// so it needs no setting of its own.
#[derive(Clone, Debug)]
pub struct BypassKey(Secret);

impl BypassKey {
    pub fn from_password(password: &str) -> Self {
        if password.is_empty() {
            return Self(Secret::new(""));
        }
        let key = hmac::Key::new(hmac::HMAC_SHA256, password.as_bytes());
        let tag = hmac::sign(&key, b"rakazo rls bypass");
        Self(Secret::new(hex::encode(tag.as_ref())))
    }

    pub fn reveal(&self) -> &str {
        self.0.reveal()
    }
}

/// The values of `app.space_id`, `app.user_id`, `app.rls_bypass` and `app.rls_bypass_key`.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Settings<'a>(pub [&'a str; 4]);

impl<'a> Settings<'a> {
    pub fn of(scope: &'a Scope, key: &'a BypassKey) -> Self {
        Self(match scope {
            Scope::Tenant { space_id, user_id } => [space_id, user_id, "off", ""],
            Scope::System { .. } => ["", "", "on", key.reveal()],
        })
    }
}
