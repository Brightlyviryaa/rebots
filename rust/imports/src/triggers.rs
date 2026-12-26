//! What can start a routine here.

use rakazo_core::js::trim;

use crate::routines::has_run;

/// The events this server receives.
#[derive(Debug, Clone, Default)]
pub struct Available {
    /// The chat apps it runs, each with the name people know it by.
    pub apps: Vec<(String, String)>,
    /// Whether it receives email for bots.
    pub email: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trigger {
    Schedule(Vec<String>),
    Webhook,
    Git,
    Message(String),
    Email,
}

impl Trigger {
    /// What starts a routine of a Grok Bot, or nothing if its schedule or event cannot be set up.
    pub(crate) fn of(routine: &crate::grok::Routine, available: &Available) -> Option<Self> {
        match routine.trigger.as_str() {
            "" | "schedule" | "scheduled" | "time" | "cron" | "interval" => {
                let mut given = [&routine.cron, &routine.when].into_iter();
                let cron = given.find(|cron| !cron.is_empty() && has_run([cron.as_str()]))?;
                Some(Self::Schedule(vec![cron.clone()]))
            }
            "webhook" | "linear" | "sentry" | "pagerduty" => Some(Self::Webhook),
            "github" => Some(Self::Git),
            "email" => available.email.then_some(Self::Email),
            name => {
                let wanted = trim(name).to_lowercase();
                let mut apps = available.apps.iter();
                let app = apps.find(|(id, name)| {
                    id.to_lowercase() == wanted || name.to_lowercase() == wanted
                })?;
                Some(Self::Message(app.0.clone()))
            }
        }
    }
}
