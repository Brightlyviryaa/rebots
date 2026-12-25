//! What a computer is: its image, limits, mounts, networks and the container made for it.

pub mod create;
pub mod gpu;
pub mod image;
pub mod limits;
pub mod locale;
pub mod mounts;
pub mod names;
pub mod proxy;
pub mod subnets;

pub use names::{bridge_name, container_name, network_name};

use serde_json::Value;

pub const HOME: &str = "/home/rakazo";
pub const UID: u32 = 1000;
pub const GID: u32 = 1000;
pub const CONTROL_PORT: u16 = 7070;
pub const VIEW_PORT: &str = "6080";

/// The text at a path of an inspected container or network.
pub fn text<'v>(value: &'v Value, pointer: &str) -> Option<&'v str> {
    value.pointer(pointer).and_then(Value::as_str)
}

/// The items of the list at a path, none when Docker leaves it out.
pub fn items<'v>(value: &'v Value, pointer: &str) -> &'v [Value] {
    match value.pointer(pointer).and_then(Value::as_array) {
        Some(items) => items,
        None => &[],
    }
}

pub fn label<'v>(info: &'v Value, name: &str) -> Option<&'v str> {
    info.pointer("/Config/Labels")?.get(name)?.as_str()
}

pub fn is_running(info: &Value) -> bool {
    info.pointer("/State/Running").and_then(Value::as_bool) == Some(true)
}

pub fn started_at(info: &Value) -> Option<&str> {
    text(info, "/State/StartedAt").filter(|started| !started.is_empty())
}

/// What a joined container knows about one of its networks.
pub fn endpoint<'v>(info: &'v Value, network: &str) -> Option<&'v Value> {
    let endpoint = info.pointer("/NetworkSettings/Networks")?.get(network)?;
    (!endpoint.is_null()).then_some(endpoint)
}

/// The network a container is on. Docker names it in `HostConfig.NetworkMode`. Podman's compatible
/// API says "bridge" there for a named network, so a bridge mode the container has not joined is
/// read as the one network it has.
pub fn network_of(info: &Value) -> Option<&str> {
    let mode = text(info, "/HostConfig/NetworkMode");
    let joined = info
        .pointer("/NetworkSettings/Networks")
        .and_then(Value::as_object);
    let Some(joined) =
        joined.filter(|joined| mode == Some("bridge") && !joined.contains_key("bridge"))
    else {
        return mode;
    };
    match joined.keys().next() {
        Some(only) if joined.len() == 1 => Some(only),
        _ => mode,
    }
}

pub fn environment(info: &Value) -> impl Iterator<Item = &str> {
    items(info, "/Config/Env").iter().filter_map(Value::as_str)
}

/// Whether the inspected container is this bot's computer in this Space.
pub fn belongs_to(info: &Value, bot: &str, space: &str, image: &str) -> bool {
    let managed =
        label(info, "rakazo.managed") == Some("true") || text(info, "/Config/Image") == Some(image);
    let labeled = label(info, "rakazo.spaceId").or_else(|| label(info, "rakazo.workspaceId"));
    managed && label(info, "rakazo.botId") == Some(bot) && labeled == Some(space)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_podmans_network_mode() {
        let on = |mode: &str, networks: Value| json!({ "HostConfig": { "NetworkMode": mode }, "NetworkSettings": { "Networks": networks } });
        assert_eq!(network_of(&on("bridge", json!({ "a": {} }))), Some("a"));
        assert_eq!(
            network_of(&on("bridge", json!({ "a": {}, "bridge": {} }))),
            Some("bridge")
        );
        assert_eq!(network_of(&on("bridge", json!({}))), Some("bridge"));
        assert_eq!(network_of(&on("b", json!({ "a": {} }))), Some("b"));
    }

    #[test]
    fn knows_a_computer_by_its_labels() {
        let info =
            |labels: Value, image: &str| json!({ "Config": { "Labels": labels, "Image": image } });
        let current =
            json!({ "rakazo.managed": "true", "rakazo.botId": "b", "rakazo.spaceId": "s" });
        assert!(belongs_to(&info(current.clone(), "other"), "b", "s", "i"));
        assert!(!belongs_to(&info(current.clone(), "i"), "b2", "s", "i"));
        assert!(!belongs_to(&info(current, "i"), "b", "s2", "i"));
        let legacy = json!({ "rakazo.botId": "b", "rakazo.workspaceId": "s" });
        assert!(belongs_to(&info(legacy.clone(), "i"), "b", "s", "i"));
        assert!(!belongs_to(&info(legacy, "other"), "b", "s", "i"));
        assert!(!belongs_to(&info(Value::Null, "i"), "b", "s", "i"));
    }
}
