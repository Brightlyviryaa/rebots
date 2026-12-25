//! Features each person turns on for themselves, or the deployment for everyone.

use rakazo_core::client_error::{ClientError, Kind};

struct Lab {
    name: &'static str,
    /// What its procedures' paths start with.
    paths: &'static [&'static str],
    refusal: (Kind, &'static str),
}

const LABS: [Lab; 4] = [
    Lab {
        name: "board",
        paths: &["boards/", "tickets/"],
        refusal: (Kind::NotFound, "Not Found"),
    },
    Lab {
        name: "calendar",
        paths: &["calendar/"],
        refusal: (Kind::Forbidden, "Calendar is not enabled for this account"),
    },
    Lab {
        name: "collections",
        paths: &["collections/"],
        refusal: (
            Kind::Forbidden,
            "Collections is not enabled for this account",
        ),
    },
    Lab {
        name: "mail",
        paths: &["mail/"],
        refusal: (Kind::Forbidden, "Mail is not enabled for this account"),
    },
];

/// The setting that turns a feature on for every account.
const FOR_EVERYONE: [(&str, &str); 1] = [("board", "TICKET_BOARD_ENABLED")];

/// Every feature people can turn on, in the order they are shown.
const FEATURES: [&str; 4] = ["mail", "calendar", "board", "collections"];

/// What this deployment turns on for everyone.
#[derive(Default)]
pub struct Deployment(Vec<&'static str>);

impl Deployment {
    pub fn from_env(env: &dyn Fn(&str) -> Option<String>) -> Self {
        let on = FOR_EVERYONE
            .iter()
            .filter(|(_, setting)| env(setting).as_deref() == Some("true"));
        Self(on.map(|(name, _)| *name).collect())
    }

    pub fn has(&self, feature: &str) -> bool {
        self.0.contains(&feature)
    }

    /// The features that are on for a person who turned these on.
    pub fn on(&self, own: &[String]) -> Vec<&'static str> {
        let on = |name: &&str| self.has(name) || own.iter().any(|own| own == name);
        FEATURES.into_iter().filter(on).collect()
    }

    /// The features each person decides on for themselves.
    pub fn optional(&self) -> Vec<&'static str> {
        FEATURES
            .into_iter()
            .filter(|name| !self.has(name))
            .collect()
    }

    /// Refuses a procedure of a feature that is off for this person.
    pub fn require(&self, path: &str, own: &[String]) -> Result<(), ClientError> {
        let of = |lab: &&Lab| lab.paths.iter().any(|start| path.starts_with(start));
        let Some(lab) = LABS.iter().find(of) else {
            return Ok(());
        };
        if self.0.contains(&lab.name) || own.iter().any(|own| own == lab.name) {
            return Ok(());
        }
        let (kind, message) = lab.refusal;
        Err(ClientError::new(kind, message))
    }
}
