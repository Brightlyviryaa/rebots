//! Features each person turns on for themselves, or the deployment for everyone.

use rakazo_core::client_error::{ClientError, Kind};

struct Lab {
    name: &'static str,
    /// What its procedures' paths start with.
    paths: &'static [&'static str],
    refusal: (Kind, &'static str),
}

const LABS: [Lab; 3] = [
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
];

/// The setting that turns a feature on for every account.
const FOR_EVERYONE: [(&str, &str); 1] = [("board", "TICKET_BOARD_ENABLED")];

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
