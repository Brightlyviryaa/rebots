//! Where an item goes: the site it is for and how it is used there.

use rakazo_contract::issue::Segment;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js;
use url::Url;

use super::Refusal;
use crate::rpc::Services;

pub const UNUSABLE: &str = "Credential cannot be used with this authentication method";

#[derive(Clone, PartialEq)]
pub struct Destination {
    pub name: String,
    /// Empty for what has no site.
    pub origin: String,
    pub auth: Value,
}

/// How an item is used, when this release knows it.
pub fn auth(services: &Services, stored: &Value) -> Option<Value> {
    services.contract.shape("vault/auth", stored).ok()
}

pub fn kind(auth: &Value) -> &str {
    auth.at("type").as_str().unwrap_or_default()
}

fn step(segment: &Segment) -> String {
    match segment {
        Segment::Key(key) => key.clone(),
        Segment::Index(index) => index.to_string(),
    }
}

impl Destination {
    /// A destination an item can be saved for, with its site in its usual form.
    pub fn new(
        services: &Services,
        name: &str,
        origin: &str,
        auth: &Value,
    ) -> Result<Self, Refusal> {
        let given: Object = [
            ("name", name.into()),
            ("origin", origin.into()),
            ("auth", auth.clone()),
        ]
        .into_iter()
        .collect();
        let shape = if services.site.private_http_secrets {
            "vault/destination/lan"
        } else {
            "vault/destination"
        };
        let known = services.contract.shape(shape, &given.into());
        let known = known.map_err(|issues| {
            let wrong = issues.iter().map(|issue| {
                let path: Vec<_> = issue.path().map(step).collect();
                let at = if path.is_empty() {
                    "credential".into()
                } else {
                    path.join(".")
                };
                format!("{at}: {}", issue.message())
            });
            let wrong = wrong.collect::<Vec<_>>().join("; ");
            Refusal::Given(format!("Invalid credential destination — {wrong}"))
        })?;
        // Only what needs a site has one by now.
        let origin = Url::parse(origin).map(|url| url.origin().ascii_serialization());
        Ok(Self {
            name: name.to_owned(),
            origin: origin.unwrap_or_default(),
            auth: known.at("auth").clone(),
        })
    }

    pub fn kind(&self) -> &str {
        kind(&self.auth)
    }

    /// Whether an item here can be saved for the other destination: only a login moves, and only to
    /// another site that keeps what it is sent private.
    pub fn can_move_to(&self, other: &Self) -> bool {
        let same = self.name == other.name && self.auth == other.auth;
        same && self.kind() == "login" && other.origin.starts_with("https://")
    }

    /// Refuses a value that no request to the site, or no command, could carry.
    pub fn check_carries(&self, value: &str) -> Result<(), Refusal> {
        let carried = match self.kind() {
            "command" => !value.contains('\0'),
            // Base64 carries anything.
            "basic" => true,
            kind => {
                let blank = [' ', '\t'];
                value
                    .chars()
                    .all(|one| one <= '\u{ff}' && !"\0\r\n".contains(one))
                    && !value.ends_with(blank)
                    && (kind == "bearer" || !value.starts_with(blank))
            }
        };
        carried
            .then_some(())
            .ok_or_else(|| Refusal::given(UNUSABLE))
    }
}

/// The variable a command item is read from: `setup-key` is `SETUP_KEY`.
pub fn variable(name: &str) -> String {
    name.to_uppercase().replace('-', "_")
}

/// Whether commands get the variable: its name is one, and changes nothing about how they run.
pub fn is_exported(services: &Services, variable: &str) -> bool {
    let named = js::length(variable) <= 64
        && !variable.starts_with(|first: char| first.is_ascii_digit())
        && variable
            .bytes()
            .all(|one| matches!(one, b'A'..=b'Z' | b'0'..=b'9' | b'_'));
    let command: Object = [("type", "command")].into_iter().collect();
    // No reserved name starts with an underscore, and no new item's can.
    let known = || {
        let name = variable.to_lowercase();
        Destination::new(services, &name, "", &command.into()).is_ok()
    };
    !variable.is_empty() && named && (variable.starts_with('_') || known())
}

/// The site of a page's address, unless it carries a username or password.
pub fn page_site(address: &str) -> Option<String> {
    if js::length(address) > 2048 {
        return None;
    }
    let url = Url::parse(address).ok()?;
    let plain = url.username().is_empty() && url.password().unwrap_or_default().is_empty();
    (matches!(url.scheme(), "http" | "https") && plain).then(|| url.origin().ascii_serialization())
}

/// A site a login also fills on, from how it was typed. No login can be saved for the others.
pub fn other_site(services: &Services, typed: &str) -> Option<String> {
    let url = Url::parse(js::trim(typed)).ok()?;
    let plain = url.username().is_empty()
        && url.password().unwrap_or_default().is_empty()
        && !url.host_str().unwrap_or_default().contains('*');
    let site = url.origin().ascii_serialization();
    let target: Object = [("origin", site.as_str())].into_iter().collect();
    let fits = plain
        && js::length(js::trim(typed)) <= 2048
        && services
            .contract
            .shape("vault/code", &target.into())
            .is_ok();
    fits.then_some(site)
}
