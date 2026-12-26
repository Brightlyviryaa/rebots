use rakazo_core::failure::Failure;
use rakazo_core::secrets::Secret;
use url::Url;

use crate::fetcher::Fetcher;

/// What a server said about the sign-in it wants.
#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub metadata: Option<Url>,
    pub scope: Option<String>,
}

pub struct SignIn;

impl SignIn {
    pub async fn token(&self) -> Result<Option<Secret>, Failure> {
        Ok(None)
    }

    pub async fn authorize(&self, _: &Fetcher, _: &Ask, _: bool) -> Result<bool, Failure> {
        Ok(false)
    }
}
