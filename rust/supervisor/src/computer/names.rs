//! Names Docker knows a computer and its network by.

use serde_json::Value;
use sha2::{Digest, Sha256};

use super::items;

pub const NETWORK_PREFIX: &str = "rakazo-computer-";

pub fn digest(value: &str) -> String {
    hex::encode(Sha256::digest(value))
}

fn first(text: &str, length: usize) -> &str {
    text.get(..length).unwrap_or(text)
}

/// The characters of an ID that Docker takes in a name, at most 40.
fn sanitized(id: &str) -> String {
    let safe: String = id
        .chars()
        .filter(|kept| kept.is_ascii_alphanumeric() || "_.-".contains(*kept))
        .take(40)
        .collect();
    if safe.is_empty() { "box".into() } else { safe }
}

pub fn container_name(bot: &str) -> String {
    format!("rakazo-bot-{}", sanitized(bot))
}

/// The digest keeps bots apart whose names look the same once sanitized.
pub fn network_name(bot: &str) -> String {
    let safe = sanitized(bot);
    format!(
        "{NETWORK_PREFIX}{}-{}",
        first(&safe, 32),
        first(&digest(bot), 32)
    )
}

/// The current name and those older supervisors used, for cleanup.
pub fn network_names(bot: &str) -> [String; 3] {
    let safe = sanitized(bot);
    [
        network_name(bot),
        format!("{NETWORK_PREFIX}{safe}"),
        format!(
            "{NETWORK_PREFIX}{}-{}",
            first(&safe, 32),
            first(&digest(bot), 8)
        ),
    ]
}

/// Host bridge of a computer network. Linux allows 15 bytes, and the host's firewall rules match
/// `rakazo-c+`.
pub fn bridge_name(bot: &str) -> String {
    format!("rakazo-c{}", first(&digest(bot), 7))
}

/// Owner label of this install's computer networks, which can share a Docker host with other
/// installs. It comes from where the computer homes live, hashed to keep host paths out.
pub fn network_owner(data_dir: &str, supervisor: Option<&Value>) -> String {
    let mount = supervisor.and_then(|info| data_mount(info, data_dir));
    let of = |key: &str| {
        mount
            .and_then(|mount| mount.get(key))
            .and_then(Value::as_str)
    };
    let root = if of("Type") == Some("volume") {
        format!("volume:{}", of("Name").unwrap_or("undefined"))
    } else {
        format!("path:{}", of("Source").unwrap_or(data_dir))
    };
    first(&digest(&root), 32).to_owned()
}

/// Where the supervisor's data directory comes from when it runs in a container.
pub fn data_mount<'v>(supervisor: &'v Value, data_dir: &str) -> Option<&'v Value> {
    items(supervisor, "/Mounts")
        .iter()
        .find(|mount| mount.get("Destination").and_then(Value::as_str) == Some(data_dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Every expected value comes from computer-spec.ts.
    #[test]
    fn names_are_the_ones_existing_computers_have() {
        assert_eq!(container_name("bot/1é"), "rakazo-bot-bot1");
        assert_eq!(container_name("é"), "rakazo-bot-box");
        assert_eq!(bridge_name("bot-1"), "rakazo-cd6c011e");
        assert_eq!(
            network_names("a-very-long-bot-identifier-that-goes-on-and-on"),
            [
                "rakazo-computer-a-very-long-bot-identifier-that--72628e0b66cb4030bbd21bb652d896e0",
                "rakazo-computer-a-very-long-bot-identifier-that-goes-on-",
                "rakazo-computer-a-very-long-bot-identifier-that--72628e0b",
            ]
        );
    }

    #[test]
    fn owner_follows_where_homes_live() {
        let volume =
            json!({ "Mounts": [{ "Destination": "/data", "Type": "volume", "Name": "v" }] });
        let bind =
            json!({ "Mounts": [{ "Destination": "/data", "Type": "bind", "Source": "/h" }] });
        let half = |text: &str| digest(text)[..32].to_owned();
        assert_eq!(network_owner("/data", Some(&volume)), half("volume:v"));
        assert_eq!(network_owner("/data", Some(&bind)), half("path:/h"));
        assert_eq!(network_owner("/data", None), half("path:/data"));
        assert_eq!(network_owner("/other", Some(&bind)), half("path:/other"));
    }
}
