//! The model a bot runs instead of its members' own. Mirrors `validateBotModelUpdate` in
//! `apps/api/src/bots/bot-model-update.ts` and `validateBotModelChange` in
//! `packages/adapters/src/models/model-selection.ts`.

use rakazo_contract::value::Value;

use super::access::runs_with;
use super::catalog::{COMPATIBLE, usable};
use super::reads::{Reads, of_account};
use super::roles::{
    NOT_ALLOWED, NOT_CONNECTED, UNKNOWN, bad, check_runs, lacks, program, thinking,
};
use super::secret::{CLI, enabled, kind};
use super::setup::Setup;
use super::{Choice, Connections};
use crate::rpc::Call;
use crate::rpc::error::Error;
use crate::spaces::policy::Policy;

/// What a bot is saved with. Without a model it runs each member's own.
#[derive(Clone, Default, PartialEq)]
pub struct Saved {
    pub provider: Option<String>,
    pub model: Option<String>,
    /// The connection to run it on, where its owner picked one.
    pub credential: Option<String>,
    pub thinking: Option<String>,
}

/// What an update changes of it.
pub struct Update {
    pub to: Saved,
    /// Whether another model or connection runs.
    pub model: bool,
    pub thinking: bool,
}

fn after(input: &Value, name: &str, saved: &Option<String>) -> Option<String> {
    match input.at(name) {
        Value::Undefined => saved.clone(),
        value => value.as_str().map(str::to_owned),
    }
}

impl Update {
    /// Refuses only what the update changes, and only what the member could not run.
    pub async fn of(call: &Call, saved: &Saved, input: &Value) -> Result<Self, Error> {
        let mut to = Saved {
            provider: after(input, "modelProvider", &saved.provider),
            model: after(input, "modelId", &saved.model),
            credential: after(input, "modelCredentialId", &saved.credential),
            thinking: after(input, "thinkingLevel", &saved.thinking),
        };
        let same = to.provider == saved.provider && to.model == saved.model;
        // A connection belongs to its model, so another one does not keep it.
        if !same && input.at("modelCredentialId").is_undefined() {
            to.credential = None;
        }
        let model = !same || to.credential != saved.credential;
        // Forms resend the level that is saved.
        let given = !input.at("thinkingLevel").is_undefined();
        let update = Self {
            thinking: given && (model || to.thinking != saved.thinking),
            model,
            to,
        };
        update.check(call).await?;
        Ok(update)
    }

    async fn check(&self, call: &Call) -> Result<(), Error> {
        // Where the Space's owner chose the model, that one already runs.
        let locked = Policy::of(&call.db, &call.actor.space_id).await?.model;
        let is_locked = locked.is_some();
        let Saved {
            provider,
            model,
            credential,
            ..
        } = &self.to;
        let filled = |text: &Option<String>| text.clone().filter(|text| !text.is_empty());
        let choice = match locked {
            Some((provider, model)) => Some(Choice::of(&provider, &model)),
            None => filled(provider)
                .zip(filled(model))
                .map(|(provider, model)| Choice {
                    credential: credential.clone(),
                    ..Choice::of(&provider, &model)
                }),
        };
        let changes = self.model && !is_locked;
        if let Some(choice) = choice.as_ref().filter(|_| changes) {
            assert_runs(call, choice).await?;
        }
        let Some(level) = self.to.thinking.as_ref().filter(|_| self.thinking) else {
            return Ok(());
        };
        let choice = match choice {
            Some(choice) if changes => choice,
            // The connection may be gone, or another member's. The model then runs on one of theirs.
            Some(choice) => match &choice.credential {
                Some(id) => {
                    let connections = Connections::new(call, &call.db);
                    let own = connections.by_id(id, Some(&choice.provider)).await?;
                    Choice {
                        credential: own.map(|own| own.id),
                        ..choice
                    }
                }
                None => choice,
            },
            None => Setup::of(call).await?.model(call),
        };
        let levels = thinking(call, &choice).await?.levels;
        match levels.filter(|levels| !levels.contains(level)) {
            Some(levels) => {
                let levels = levels.join(", ");
                Err(bad(format!("Thinking level must be one of: {levels}")))
            }
            None => Ok(()),
        }
    }
}

/// Refuses a model that the member's connection for it does not run.
async fn assert_runs(call: &Call, choice: &Choice) -> Result<(), Error> {
    let models = &call.services.site.models;
    let (provider, model) = (choice.provider.as_str(), choice.model.as_str());
    if !models.allows(provider) {
        return Err(bad(NOT_ALLOWED));
    }
    let reads = Reads::new(call);
    let connection = Connections::sharing(&reads, &call.db)
        .serving(choice)
        .await?;
    let Some(connection) = connection else {
        return Err(bad(NOT_CONNECTED));
    };
    let secret = &connection.secret_id;
    let known =
        models.catalog.has(provider, model) || reads.lists(secret, provider, model, true).await?;
    let program = program(provider);
    if let Some(program) = program {
        check_runs(call, program).await?;
    }
    if provider == COMPATIBLE || program.is_some() {
        let missing = lacks(&reads, Some(&connection), choice, true, false).await?;
        if let Some(message) = missing {
            return Err(bad(message));
        }
    } else if !known && connection.default_model.as_deref() != Some(model) {
        return Err(bad(UNKNOWN));
    }
    if !known {
        return Ok(());
    }
    // One that cannot be read fails when it runs, not as a sign-in that lacks the model.
    let Some(stored) = reads.stored(secret).await? else {
        return Ok(());
    };
    if kind(&stored) == CLI {
        let offered = enabled(&stored).unwrap_or_default();
        let asked = usable(Some(model));
        if offered.iter().any(|id| Some(id.as_str()) == asked) {
            return Ok(());
        }
        return Err(bad("Choose a model offered by this local CLI connection."));
    }
    if runs_with(provider, model, Some(kind(&stored)), None) {
        return Ok(());
    }
    let listed = of_account(&reads.asker, secret, &stored, true).await;
    if listed.is_some_and(|listed| listed.iter().any(|listed| listed.id == model)) {
        return Ok(());
    }
    let message =
        "This model is not available with your current sign-in. Choose another model in Settings.";
    Err(bad(message))
}
