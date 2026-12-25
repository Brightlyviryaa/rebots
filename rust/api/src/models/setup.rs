//! What runs for a member's bots unless a bot has a model of its own. Mirrors `modelSetup` in
//! `apps/api/src/routes/shared.ts`.

use super::catalog::canonical;
use super::deployment::Settings;
use super::{Choice, Connections, Main};
use crate::rpc::Call;
use crate::rpc::error::Error;

pub struct Setup {
    pub settings: Settings,
    /// The member's own main model, where a connection serves it.
    pub main: Option<Main>,
    /// Whether an admin set a model for everyone.
    pub shared: bool,
}

impl Setup {
    pub async fn of(call: &Call) -> Result<Self, Error> {
        let settings = Settings::load(&call.db).await?;
        let main = Connections::new(call, &call.db).main(None).await?;
        let main = main.filter(|main| main.connection.is_some() || main.organization);
        let shared = settings.shared(&call.services.site.models).is_some();
        Ok(Self {
            settings,
            main,
            shared,
        })
    }

    /// The model, and the connection it is to run on.
    pub fn model(&self, call: &Call) -> Choice {
        let models = &call.services.site.models;
        let model = match &self.main {
            Some(main) => Some(Choice::of(&main.provider, &main.model)),
            None => self.settings.main(models),
        };
        let model = model.unwrap_or_else(|| Choice::of(&models.provider, &models.model));
        let connection = self.main.as_ref().and_then(|main| main.connection.as_ref());
        Choice {
            provider: canonical(&model.provider).to_owned(),
            credential: connection.map(|connection| connection.id.clone()),
            ..model
        }
    }

    /// Whether nothing runs until the member connects a model.
    pub fn missing(&self, call: &Call) -> bool {
        let site = &call.services.site;
        !site.scripted && self.main.is_none() && !site.models.configured && !self.shared
    }
}
