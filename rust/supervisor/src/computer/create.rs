//! The container made for a computer, and whether an existing one still fits the settings.

use rakazo_core::failure::Failure;
use rakazo_core::js::parse_json;
use serde_json::{Map, Value, json};

use super::gpu::{self, Gpu};
use super::limits::Limits;
use super::locale::ComputerLocale;
use super::mounts::{self, Mount};
use super::names::data_mount;
use super::{CONTROL_PORT, HOME, VIEW_PORT, items, proxy, text};
use crate::generated::computer;
use rakazo_core::paths;

/// Where a bot's home is, as Docker sees it.
pub enum Home {
    Folder(String),
    Volume { name: String, subpath: String },
}

pub struct NewComputer<'a> {
    pub image: &'a str,
    pub bot: &'a str,
    pub space: &'a str,
    pub home: &'a Home,
    pub user: &'a str,
    pub control_token: &'a str,
    pub network: Option<&'a str>,
    pub publish_control: bool,
    pub limits: &'a Limits,
    pub dns: &'a [String],
    pub mounts: &'a [Mount],
    pub gpu: Option<&'a Gpu>,
    pub compute_gpus: Option<i64>,
    pub pac_url: Option<&'a str>,
    pub locale: &'a ComputerLocale,
}

pub const BASE_ENV: [&str; 4] = [
    "HOME=/home/rakazo",
    "PATH=/home/rakazo/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin",
    "NPM_CONFIG_PREFIX=/home/rakazo/.local",
    "PIP_USER=1",
];

/// The version as numbers, or nothing for a daemon that does not say it that way.
fn api_version(version: &str) -> Option<(u32, u32)> {
    let (major, minor) = version.split_once('.')?;
    let number = |part: &str| {
        let digits = !part.is_empty() && part.bytes().all(|digit| digit.is_ascii_digit());
        part.parse().ok().filter(|_| digits)
    };
    Some((number(major)?, number(minor)?))
}

pub fn api_at_least(version: &str, least: (u32, u32)) -> bool {
    api_version(version).is_some_and(|version| version >= least)
}

impl Home {
    /// Finds the home on the Docker host from where the supervisor sees it.
    pub async fn locate(
        path: &str,
        data_dir: &str,
        supervisor: Option<&Value>,
        api_version: impl Future<Output = Result<String, Failure>>,
    ) -> Result<Self, Failure> {
        let inside = paths::below(data_dir, path)
            .ok_or_else(|| Failure::new("computer home must be inside the data directory"))?;
        let mount = supervisor.and_then(|info| data_mount(info, data_dir));
        let of = |key| {
            let value = mount.and_then(|mount| text(mount, key));
            value.filter(|value| !value.is_empty())
        };
        let source = of("/Source");
        if of("/Type") == Some("volume") {
            let name =
                of("/Name").ok_or_else(|| Failure::new("computer data volume has no name"))?;
            if api_at_least(&api_version.await?, (1, 45)) {
                return Ok(Self::Volume {
                    name: name.to_owned(),
                    subpath: inside.to_owned(),
                });
            }
            // An older API could ignore the subpath and expose the whole volume, so the bot's own
            // folder in it is bound instead.
            if source.is_none() {
                return Err(Failure::new(
                    "Docker Engine 26+ (API 1.45+) is required for bot home volume subpaths",
                ));
            }
        }
        Ok(Self::Folder(match source {
            Some(source) => paths::join(&[source, inside]),
            None => path.to_owned(),
        }))
    }

    /// Whether a container has the volume mounted; a bound folder is fixed by the network's owner
    /// and needs no check.
    pub fn matches(&self, info: &Value) -> bool {
        let Self::Volume { name, subpath } = self else {
            return true;
        };
        items(info, "/HostConfig/Mounts").iter().any(|mount| {
            text(mount, "/Target") == Some(HOME)
                && text(mount, "/Type") == Some("volume")
                && text(mount, "/Source") == Some(name)
                && text(mount, "/VolumeOptions/Subpath") == Some(subpath)
                && mount.get("ReadOnly").and_then(Value::as_bool) != Some(true)
        })
    }
}

impl NewComputer<'_> {
    fn environment(&self) -> Vec<String> {
        let mut env = computer().cache_env.clone();
        env.push("DISPLAY=:1".into());
        env.extend(BASE_ENV.map(str::to_owned));
        env.push(format!(
            "RAKAZO_COMPUTER_CONTROL_TOKEN={}",
            self.control_token
        ));
        if self.gpu.is_some() {
            env.push(gpu::BROWSER_ENV.into());
        }
        env.extend(self.locale.environment());
        env.extend(self.pac_url.map(|url| format!("{}={url}", proxy::PAC_ENV)));
        env
    }

    fn host(&self, bindings: Value) -> Value {
        let mut host = Map::new();
        let mut mounted: Vec<Value> = Vec::new();
        match self.home {
            Home::Volume { name, subpath } => mounted.push(json!({
                "Type": "volume",
                "Source": name,
                "Target": HOME,
                "VolumeOptions": { "NoCopy": true, "Subpath": subpath },
            })),
            Home::Folder(path) => {
                host.insert("Binds".into(), json!([format!("{path}:{HOME}")]));
            }
        }
        mounted.extend(self.mounts.iter().map(Mount::settings));
        if !mounted.is_empty() {
            host.insert("Mounts".into(), mounted.into());
        }
        host.insert("PortBindings".into(), bindings);
        host.insert("ShmSize".into(), (256 * 1024 * 1024).into());
        host.insert("CapDrop".into(), json!(["ALL"]));
        host.insert("SecurityOpt".into(), json!(["no-new-privileges:true"]));
        self.limits.add_to(&mut host);
        host.insert("ReadonlyPaths".into(), json!(["/usr/share/novnc"]));
        host.insert("AutoRemove".into(), false.into());
        host.insert(
            "NetworkMode".into(),
            self.network.unwrap_or("bridge").into(),
        );
        if !self.dns.is_empty() {
            host.insert("Dns".into(), json!(self.dns));
        }
        if let Some(gpu) = self.gpu {
            gpu.add_to(&mut host);
        }
        if let Some(count) = self.compute_gpus {
            // No driver named: Docker picks whichever one on the host provides GPUs.
            host.insert(
                "DeviceRequests".into(),
                json!([{ "Count": count, "Capabilities": [["gpu"]] }]),
            );
        }
        Value::Object(host)
    }

    pub fn options(&self) -> Value {
        let mut ports = vec![format!("{VIEW_PORT}/tcp")];
        if self.publish_control {
            ports.push(format!("{CONTROL_PORT}/tcp"));
        }
        let each = |value: Value| -> Value {
            let ports = ports.iter().map(|port| (port.clone(), value.clone()));
            Value::Object(ports.collect())
        };
        let mut labels = Map::new();
        labels.insert("rakazo.managed".into(), "true".into());
        labels.insert("rakazo.botId".into(), self.bot.into());
        labels.insert("rakazo.spaceId".into(), self.space.into());
        mounts::add_label(self.mounts, &mut labels);
        json!({
            "Image": self.image,
            "User": self.user,
            "Tty": true,
            "Env": self.environment(),
            "Labels": labels,
            "ExposedPorts": each(json!({})),
            "HostConfig": self.host(each(json!([{ "HostIp": "127.0.0.1", "HostPort": "0" }]))),
            "WorkingDir": HOME,
        })
    }
}

/// Whether a container computes on the configured GPUs, which are fixed when it is created.
pub fn compute_gpus_match(info: &Value, desired: Option<i64>) -> bool {
    match (items(info, "/HostConfig/DeviceRequests"), desired) {
        ([], None) => true,
        ([request], Some(count)) => request.get("Count").and_then(Value::as_i64) == Some(count),
        _ => false,
    }
}

fn host_port(binding: &Value) -> Option<&str> {
    let port = binding.get("HostPort")?.as_str()?;
    let digits = (1..=5).contains(&port.len()) && port.bytes().all(|digit| digit.is_ascii_digit());
    let number: u32 = port.parse().ok().filter(|_| digits)?;
    (1..=65_535).contains(&number).then_some(port)
}

fn control_bindings(ports: Option<&Value>) -> &[Value] {
    let bindings = ports.and_then(|ports| ports.get(format!("{CONTROL_PORT}/tcp")));
    bindings
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn on_loopback(binding: &Value) -> bool {
    text(binding, "/HostIp") == Some("127.0.0.1")
}

/// Whether the control port is published as the setting says. Looks at the configuration, so a
/// stopped container without a runtime port matches too.
pub fn control_port_matches(info: &Value, publish: bool) -> bool {
    let bindings = control_bindings(info.pointer("/HostConfig/PortBindings"));
    if !publish {
        return bindings.is_empty();
    }
    let assigned = |binding: &Value| {
        matches!(text(binding, "/HostPort"), Some("" | "0")) || host_port(binding).is_some()
    };
    !bindings.is_empty()
        && bindings
            .iter()
            .all(|binding| on_loopback(binding) && assigned(binding))
}

/// The published control port, only when every binding is on loopback.
pub fn published_control_port(info: &Value) -> Option<&str> {
    let bindings = control_bindings(info.pointer("/NetworkSettings/Ports"));
    if !bindings.iter().all(on_loopback) {
        return None;
    }
    bindings.iter().find_map(host_port)
}

/// The JSON a helper in the computer printed.
pub fn printed(output: &str) -> Result<Value, Failure> {
    parse_json(output)
        .map_err(|error| Failure::named("SyntaxError", format!("Unexpected output: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn computer(home: &Home) -> Value {
        let limits = Limits::from_env(&|_| None).unwrap();
        let locale = ComputerLocale::resolve(Some("Asia/Tokyo"), Some("ja"));
        NewComputer {
            image: "i",
            bot: "b",
            space: "s",
            home,
            user: "1000:1000",
            control_token: "t",
            network: Some("n"),
            publish_control: true,
            limits: &limits,
            dns: &["1.1.1.1".into()],
            mounts: &mounts::from_setting(Some("/a:/mnt/a"), &[]).unwrap(),
            gpu: Some(&Gpu {
                node: "/dev/dri/renderD128".into(),
                gid: 44,
            }),
            compute_gpus: Some(-1),
            pac_url: Some("data:,a"),
            locale: &locale,
        }
        .options()
    }

    #[test]
    fn a_new_computer_matches_its_own_settings() {
        let home = Home::Volume {
            name: "v".into(),
            subpath: "homes/b".into(),
        };
        let made = computer(&home);
        let info = json!({ "Config": made, "HostConfig": made["HostConfig"] });
        assert!(home.matches(&info));
        assert!(control_port_matches(&info, true) && !control_port_matches(&info, false));
        assert!(compute_gpus_match(&info, Some(-1)) && !compute_gpus_match(&info, None));
        assert!(proxy::pac_matches(&info, Some("data:,a")));
        assert!(proxy::dns_matches(&info, &["1.1.1.1".into()]));
        assert!(mounts::matches(
            &info,
            &mounts::from_setting(Some("/a:/mnt/a"), &[]).unwrap()
        ));
        let other = Home::Volume {
            name: "v".into(),
            subpath: "homes/c".into(),
        };
        assert!(!other.matches(&info));
        assert_eq!(made["HostConfig"]["CapDrop"], json!(["ALL"]));
        assert_eq!(
            made["HostConfig"]["PortBindings"]["7070/tcp"][0]["HostIp"],
            "127.0.0.1"
        );
        let bound = computer(&Home::Folder("/h/b".into()));
        assert_eq!(bound["HostConfig"]["Binds"], json!(["/h/b:/home/rakazo"]));
    }

    #[test]
    fn control_stays_on_loopback() {
        let info = |ip: &str, port: &str| {
            let ports = json!({ "7070/tcp": [{ "HostIp": ip, "HostPort": port }] });
            json!({ "NetworkSettings": { "Ports": ports }, "HostConfig": { "PortBindings": ports } })
        };
        assert_eq!(
            published_control_port(&info("127.0.0.1", "5000")),
            Some("5000")
        );
        assert!(control_port_matches(&info("127.0.0.1", ""), true));
        for (ip, port) in [("0.0.0.0", "5000"), ("127.0.0.1", "70000"), ("", "1")] {
            assert_eq!(published_control_port(&info(ip, port)), None);
            assert!(!control_port_matches(&info(ip, port), true));
        }
    }

    #[tokio::test]
    async fn finds_homes_on_the_docker_host() {
        let locate = async |mount: Value, version: &str| {
            let info = json!({ "Mounts": [mount] });
            let version = version.to_owned();
            Home::locate("/data/homes/b", "/data", Some(&info), async { Ok(version) }).await
        };
        let volume = |source: &str| json!({ "Destination": "/data", "Type": "volume", "Name": "v", "Source": source });
        assert!(matches!(
            locate(volume("/v"), "1.45").await,
            Ok(Home::Volume { subpath, .. }) if subpath == "homes/b"
        ));
        assert!(matches!(
            locate(volume("/v"), "1.44").await,
            Ok(Home::Folder(path)) if path == "/v/homes/b"
        ));
        assert!(locate(volume(""), "").await.is_err());
        let version = async { Ok(String::new()) };
        assert!(
            Home::locate("/database/b", "/data", None, version)
                .await
                .is_err()
        );
        assert!(!api_at_least("1.x", (1, 0)) && api_at_least("2.0", (1, 45)));
    }
}
