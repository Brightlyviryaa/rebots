//! The host GPU render node passed into every computer (`SANDBOX_COMPUTER_GPU`).

use std::os::unix::fs::{FileTypeExt, MetadataExt};

use rakazo_core::js::trim;
use serde_json::{Map, Value, json};

use super::{environment, items};

/// Tells the computer's browser to render on the node.
pub const BROWSER_ENV: &str = "RAKAZO_BROWSER_GPU=1";
/// DRM's character device major; render nodes take minors from 128, below are display nodes.
const DRM_MAJOR: u32 = 226;
const DRM_RENDER_MINOR: u32 = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gpu {
    /// `/dev/dri/renderD<N>`, at the same path inside the computer.
    pub node: String,
    /// Group that owns the node on the host; the computer user joins it to open the node.
    pub gid: u32,
}

struct Device {
    symlink: bool,
    character: bool,
    number: u64,
    gid: u32,
}

/// Why a device is not a DRM render node.
fn problem(device: &Device) -> Option<String> {
    if device.symlink {
        return Some("is a symlink; name the render node itself".into());
    }
    if !device.character {
        return Some("is not a character device".into());
    }
    let (major, minor) = (
        rustix::fs::major(device.number),
        rustix::fs::minor(device.number),
    );
    (major != DRM_MAJOR || minor < DRM_RENDER_MINOR).then(|| {
        format!("is device {major}:{minor}, not a DRM render node ({DRM_MAJOR}:{DRM_RENDER_MINOR} and up)")
    })
}

/// Looks at the host object itself: Docker follows a symlink to whatever device it names, so a
/// display node could be passed in by name alone.
fn look(node: &str) -> Option<Device> {
    let found = std::fs::symlink_metadata(node).ok()?;
    Some(Device {
        symlink: found.file_type().is_symlink(),
        character: found.file_type().is_char_device(),
        number: found.rdev(),
        gid: found.gid(),
    })
}

fn checked(node: &str, look: impl Fn(&str) -> Option<Device>) -> Result<Gpu, String> {
    let digits = node.strip_prefix("/dev/dri/renderD").unwrap_or_default();
    if digits.is_empty() || !digits.bytes().all(|digit| digit.is_ascii_digit()) {
        return Err("expected /dev/dri/renderD<N>".into());
    }
    let device = look(node)
        .ok_or("the supervisor cannot see it; give the supervisor /dev/dri:/dev/dri:ro")?;
    if let Some(problem) = problem(&device) {
        return Err(format!("{node} {problem}"));
    }
    // Every computer user joins the node's group; group 0 would reach root-group files.
    if device.gid == 0 {
        return Err(format!(
            "{node} is owned by group 0; give the node its own group, such as render"
        ));
    }
    Ok(Gpu {
        node: node.to_owned(),
        gid: device.gid,
    })
}

impl Gpu {
    pub fn from_setting(value: Option<&str>) -> Result<Option<Self>, String> {
        let node = trim(value.unwrap_or_default());
        if node.is_empty() {
            return Ok(None);
        }
        checked(node, look)
            .map(Some)
            .map_err(|reason| format!("Unsupported SANDBOX_COMPUTER_GPU \"{node}\": {reason}"))
    }

    pub fn add_to(&self, host: &mut Map<String, Value>) {
        host.insert(
            "Devices".into(),
            json!([{ "PathOnHost": self.node, "PathInContainer": self.node, "CgroupPermissions": "rw" }]),
        );
        host.insert("GroupAdd".into(), json!([self.gid.to_string()]));
    }
}

/// Whether a computer has exactly the configured node and the browser setting that goes with it.
pub fn matches(info: &Value, desired: Option<&Gpu>) -> bool {
    let devices = items(info, "/HostConfig/Devices");
    let groups = items(info, "/HostConfig/GroupAdd");
    let browser = environment(info).any(|entry| entry == BROWSER_ENV);
    let Some(gpu) = desired else {
        return devices.is_empty() && groups.is_empty() && !browser;
    };
    let ([device], [group]) = (devices, groups) else {
        return false;
    };
    let is = |key: &str| device.get(key).and_then(Value::as_str);
    browser
        && is("PathOnHost") == Some(&gpu.node)
        && is("PathInContainer") == Some(&gpu.node)
        // Podman reports no permissions at all; only an explicit other value means read-only.
        && matches!(is("CgroupPermissions"), None | Some("" | "rw"))
        && group.as_str() == Some(&gpu.gid.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_only_a_real_render_node() {
        let node = |major, minor, gid| {
            move |_: &str| {
                Some(Device {
                    symlink: false,
                    character: true,
                    number: rustix::fs::makedev(major, minor),
                    gid,
                })
            }
        };
        let path = "/dev/dri/renderD128";
        let gpu = checked(path, node(226, 128, 44)).unwrap();
        assert_eq!(gpu.gid, 44);
        assert!(checked(path, node(226, 0, 44)).is_err());
        assert!(checked(path, node(1, 128, 44)).is_err());
        assert!(checked(path, node(226, 128, 0)).is_err());
        assert!(checked("/dev/dri/card0", node(226, 128, 44)).is_err());
        assert!(checked(path, |_| None).is_err());
        assert!(
            checked(path, |_| Some(Device {
                symlink: true,
                character: false,
                number: 0,
                gid: 44
            }))
            .is_err()
        );

        let mut host = Map::new();
        gpu.add_to(&mut host);
        let mut info = json!({ "HostConfig": host, "Config": { "Env": [BROWSER_ENV] } });
        assert!(matches(&info, Some(&gpu)));
        assert!(!matches(&info, None));
        info["HostConfig"]["Devices"][0]["CgroupPermissions"] = "r".into();
        assert!(!matches(&info, Some(&gpu)));
        assert!(matches(&json!({}), None));
    }
}
