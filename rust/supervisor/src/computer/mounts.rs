//! Host directories mounted into every computer (`SANDBOX_COMPUTER_MOUNTS`).

use rakazo_core::js::{parse_json, trim};
use rakazo_core::paths;
use serde_json::{Map, Value, json};

use super::{HOME, items, label, text};

/// Container paths a mount may sit under: outside the home and every system directory.
const TARGET_ROOTS: [&str; 3] = ["/mnt", "/media", "/srv"];
/// Host paths no computer may see, nor any directory holding one: the Docker socket and runtime
/// state, kernel interfaces, host configuration and Docker's own storage.
const DENIED_SOURCES: [&str; 9] = [
    "/var/run",
    "/run",
    "/proc",
    "/sys",
    "/dev",
    "/etc",
    "/boot",
    "/root",
    "/var/lib/docker",
];
/// Each mount's configured source by target. Docker Desktop stores a bind source as its own VM
/// path, so the inspected one cannot be compared with the setting.
const SOURCES_LABEL: &str = "rakazo.mountSources";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub source: String,
    target: String,
    read_only: bool,
    /// Mounts made later under the source, such as a remounted network share, reach the computer.
    rslave: bool,
}

/// Docker reports mounts without a trailing slash.
fn clean(path: &str) -> String {
    let path = paths::normalize(path);
    match path.trim_end_matches('/') {
        "" => "/".into(),
        kept => kept.to_owned(),
    }
}

fn overlap(a: &str, b: &str) -> bool {
    let within = |child: &str, parent: &str| {
        child == parent
            || parent == "/"
            || child
                .strip_prefix(parent)
                .is_some_and(|rest| rest.starts_with('/'))
    };
    within(a, b) || within(b, a)
}

/// Refuses a source that is, holds, or sits inside a protected host path: the fixed list plus the
/// caller's own, such as the bot homes' data directory and the Docker socket.
pub fn check_sources<'p>(
    sources: impl Iterator<Item = &'p str>,
    protected: &[&str],
) -> Result<(), String> {
    let own = protected.iter().filter(|path| path.starts_with('/'));
    let denied: Vec<String> = DENIED_SOURCES
        .iter()
        .map(|path| (*path).to_owned())
        .chain(own.map(|path| clean(path)))
        .collect();
    for source in sources {
        if let Some(hit) = denied.iter().find(|path| overlap(source, path)) {
            return Err(format!(
                "Unsupported SANDBOX_COMPUTER_MOUNTS source \"{source}\": overlaps protected host path {hit}"
            ));
        }
    }
    Ok(())
}

fn parse(entry: &str, before: &[Mount]) -> Result<Mount, String> {
    let mut parts = entry.split(':').map(trim);
    let source = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();
    let options: Vec<&str> = parts.collect();
    if source.is_empty() || target.is_empty() {
        return Err("expected source:target[:ro|rw|rslave]".into());
    }
    if !source.starts_with('/') || !target.starts_with('/') {
        return Err("source and target must be absolute paths".into());
    }
    if [source, target]
        .iter()
        .any(|path| path.split('/').any(|part| part == ".."))
    {
        return Err("paths must not contain ..".into());
    }
    let (source, target) = (clean(source), clean(target));
    let below = |root: &str| {
        let rest = target.strip_prefix(root);
        rest.is_some_and(|rest| rest.starts_with('/'))
    };
    if !TARGET_ROOTS.iter().any(|root| below(root)) {
        return Err(format!("target must be below {}", TARGET_ROOTS.join(", ")));
    }
    if let Some(unknown) = options
        .iter()
        .find(|option| !["ro", "rw", "rslave"].contains(option))
    {
        return Err(format!("unknown option \"{unknown}\""));
    }
    let has = |option| options.contains(&option);
    if has("ro") && has("rw") {
        return Err("both ro and rw".into());
    }
    // Mounts propagated in later keep their own flags, so read-only cannot be promised.
    if has("rslave") && !has("rw") {
        return Err("rslave requires rw".into());
    }
    if let Some(other) = before.iter().find(|other| overlap(&other.target, &target)) {
        return Err(format!("target overlaps {}", other.target));
    }
    Ok(Mount {
        source,
        target,
        read_only: !has("rw"),
        rslave: has("rslave"),
    })
}

/// Comma-separated `source:target[:option...]` entries with options `ro` (default), `rw` and
/// `rslave`.
pub fn from_setting(value: Option<&str>, protected: &[&str]) -> Result<Vec<Mount>, String> {
    let mut mounts = Vec::new();
    let entries = value.unwrap_or_default().split(',').map(trim);
    for entry in entries.filter(|entry| !entry.is_empty()) {
        let mount = parse(entry, &mounts).map_err(|reason| {
            format!("Unsupported SANDBOX_COMPUTER_MOUNTS entry \"{entry}\": {reason}")
        })?;
        mounts.push(mount);
    }
    let sources = mounts.iter().map(|mount| mount.source.as_str());
    check_sources(sources, protected)?;
    // Docker follows symlinks in a bind source, so also check where a visible one points.
    let real: Vec<String> = mounts
        .iter()
        .filter_map(|mount| {
            let real = std::fs::canonicalize(&mount.source).ok()?;
            Some(real.to_string_lossy().into_owned())
        })
        .collect();
    check_sources(real.iter().map(String::as_str), protected)?;
    Ok(mounts)
}

impl Mount {
    pub fn settings(&self) -> Value {
        let mut settings = json!({
            "Type": "bind",
            "Source": self.source,
            "Target": self.target,
            "ReadOnly": self.read_only,
        });
        if let Some(settings) = settings.as_object_mut().filter(|_| self.rslave) {
            settings.insert("BindOptions".into(), json!({ "Propagation": "rslave" }));
        }
        settings
    }

    fn is(&self, bind: &Value) -> bool {
        let propagation = text(bind, "/BindOptions/Propagation");
        text(bind, "/Target") == Some(&self.target)
            && (bind.get("ReadOnly").and_then(Value::as_bool) == Some(true)) == self.read_only
            && propagation == self.rslave.then_some("rslave")
    }
}

pub fn add_label(mounts: &[Mount], labels: &mut Map<String, Value>) {
    if !mounts.is_empty() {
        let sources: Map<String, Value> = mounts
            .iter()
            .map(|mount| (mount.target.clone(), mount.source.clone().into()))
            .collect();
        labels.insert(
            SOURCES_LABEL.into(),
            Value::Object(sources).to_string().into(),
        );
    }
}

/// Whether a container carries exactly the configured mounts, which are fixed when it is created.
pub fn matches(info: &Value, desired: &[Mount]) -> bool {
    let binds: Vec<&Value> = items(info, "/HostConfig/Mounts")
        .iter()
        .filter(|mount| {
            text(mount, "/Type") == Some("bind") && text(mount, "/Target") != Some(HOME)
        })
        .collect();
    let labeled: Option<Value> =
        label(info, SOURCES_LABEL).and_then(|sources| parse_json(sources).ok());
    let source = |target: &str| labeled.as_ref()?.get(target)?.as_str();
    binds.len() == desired.len()
        && desired.iter().all(|want| {
            source(&want.target) == Some(&want.source) && binds.iter().any(|bind| want.is(bind))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_mounts_that_open_the_host() {
        let refused = |value: &str| from_setting(Some(value), &["/data/", ""]).unwrap_err();
        for (value, reason) in [
            ("/a", "expected source:target"),
            ("a:/mnt/a", "must be absolute"),
            ("/a/../etc:/mnt/a", "must not contain .."),
            (
                "/a:/home/rakazo/a",
                "target must be below /mnt, /media, /srv",
            ),
            ("/a:/mnt", "target must be below"),
            ("/a:/mnt/a:exec", "unknown option \"exec\""),
            ("/a:/mnt/a:ro:rw", "both ro and rw"),
            ("/a:/mnt/a:rslave", "rslave requires rw"),
            ("/a:/mnt/a,/b:/mnt/a/b", "target overlaps /mnt/a"),
            ("/:/mnt/a", "overlaps protected host path"),
            ("/var:/mnt/a", "protected host path /var/run"),
            ("/etc/ssh:/mnt/a", "protected host path /etc"),
            ("/data/homes:/mnt/a", "protected host path /data"),
        ] {
            assert!(
                refused(value).contains(reason),
                "{value}: {}",
                refused(value)
            );
        }
        let folder = tempfile::tempdir().unwrap();
        let link = folder.path().join("link");
        std::os::unix::fs::symlink("/etc", &link).unwrap();
        assert!(refused(&format!("{}:/mnt/a", link.display())).contains("/etc"));
    }

    #[test]
    fn finds_its_mounts_in_a_container() {
        let mounts = from_setting(Some("/a/:/mnt//a , /etcetera:/srv/b:rw:rslave,"), &[]).unwrap();
        assert_eq!(mounts[0].settings()["ReadOnly"], true);
        assert_eq!(mounts[0].target, "/mnt/a");
        let mut labels = Map::new();
        add_label(&mounts, &mut labels);
        let mut settings: Vec<Value> = mounts.iter().map(Mount::settings).collect();
        settings.push(json!({ "Type": "bind", "Target": HOME }));
        // Docker Desktop's own path for the source.
        settings[0]["Source"] = "/host_mnt/a".into();
        let mut info =
            json!({ "Config": { "Labels": labels }, "HostConfig": { "Mounts": settings } });
        assert!(matches(&info, &mounts));
        assert!(!matches(&info, &mounts[..1]));
        info["HostConfig"]["Mounts"][1]["BindOptions"] = Value::Null;
        assert!(!matches(&info, &mounts));
        assert!(matches(&json!({}), &[]));
    }
}
