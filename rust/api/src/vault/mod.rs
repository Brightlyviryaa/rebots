//! What a member keeps for their bots to sign in, pay and fill forms with: in their account's vault,
//! or in a Space's own. Mirrors `packages/adapters/src/secrets`.

pub mod activity;
pub mod bots;
pub mod destination;
pub mod import;
pub mod items;
pub mod logins;
pub mod save;
mod values;

use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_db::query::{Queries, Retryable, Transaction};

use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::overrides::{Holder, Setting, lock_settings};

const CHANGED: &str = "Vault changed while saving; retry";

/// The vault a call is about: one it names, or else the one its Space uses.
pub struct Scope<'a> {
    pub call: &'a Call,
    pub asked: Option<Holder>,
    /// An account item's bots are read and chosen in every Space that uses the account's vault,
    /// instead of in this one alone.
    pub every_space: bool,
}

/// Whose items a vault holds: a member's, for one Space or for all that have no vault of their own.
#[derive(PartialEq)]
struct Vault {
    user_id: String,
    space_id: Option<String>,
}

/// Which rows a vault holds. The parameters are its member and its Space.
const HELD: &str = r#""userId" = $1 AND "spaceId" IS NOT DISTINCT FROM $2"#;

/// Why an item was not saved.
pub enum Refusal {
    /// A login for the same site and username is saved already.
    Repeat,
    Full,
    /// The Space keeps no vault of its own, so nothing would read what is saved there.
    NotInUse,
    /// What the person gave, in words that never quote the value.
    Given(String),
    /// Another save took the name of a new item.
    Taken,
    /// What the save depends on cannot be read now, or changed.
    Later(&'static str),
    /// It lost to another save, so it can run again from the start.
    Lost(&'static str),
    Other(Error),
}

impl<T: Into<Error>> From<T> for Refusal {
    fn from(error: T) -> Self {
        Self::Other(error.into())
    }
}

impl Retryable for Refusal {
    fn can_run_again(&self) -> bool {
        match self {
            Self::Lost(_) => true,
            Self::Other(error) => error.can_run_again(),
            _ => false,
        }
    }
}

impl Refusal {
    fn given(message: &str) -> Self {
        Self::Given(message.into())
    }

    pub fn into_error(self) -> Error {
        let (kind, message) = match self {
            Self::Repeat => {
                let message = "A login for this site and username is already saved";
                (Kind::BadRequest, message.into())
            }
            Self::Full => (Kind::BadRequest, "Credential limit reached".into()),
            Self::NotInUse => {
                let message = "This Space uses the account vault";
                (Kind::BadRequest, message.into())
            }
            Self::Given(message) => (Kind::BadRequest, message),
            Self::Later(message) => (Kind::Conflict, message.into()),
            Self::Lost(message) => return Error::Conflict(message),
            Self::Taken => {
                return Failure::new("A credential with this name is already saved").into();
            }
            Self::Other(error) => return error,
        };
        ClientError::new(kind, message).into()
    }
}

impl<'a> Scope<'a> {
    pub fn new(call: &'a Call, asked: Option<Holder>) -> Self {
        Self {
            call,
            asked,
            every_space: false,
        }
    }

    pub async fn holder(&self, db: &impl Queries) -> Result<Holder, Error> {
        Holder::in_use(db, &self.call.actor, Setting::Credentials, self.asked).await
    }

    async fn vault(&self, db: &impl Queries) -> Result<Vault, Error> {
        let actor = &self.call.actor;
        let own = self.holder(db).await? == Holder::Space;
        Ok(Vault {
            user_id: actor.user_id.clone(),
            space_id: own.then(|| actor.space_id.clone()),
        })
    }

    /// Refuses a write to a Space's vault once the Space uses the account's.
    async fn check_in_use(&self, db: &impl Queries) -> Result<(), Refusal> {
        if self.asked != Some(Holder::Space) {
            return Ok(());
        }
        let used = Holder::in_use(db, &self.call.actor, Setting::Credentials, None).await?;
        (used == Holder::Space)
            .then_some(())
            .ok_or(Refusal::NotInUse)
    }

    /// Puts a write after any change of which vault the Space uses, and after every other write of
    /// the member: Spaces without a vault of their own share the account's.
    async fn lock(&self, tx: &Transaction) -> Result<(), Error> {
        lock_settings(tx, &self.call.actor).await?;
        let sql = r#"SELECT 1 FROM "user" WHERE "id" = $1 FOR UPDATE"#;
        tx.rows(sql, &[&self.call.actor.user_id]).await?;
        Ok(())
    }
}

pub fn not_found() -> Error {
    ClientError::new(Kind::NotFound, "Credential not found").into()
}
