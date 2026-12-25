//! The supervisor's settings, read once. Anything invalid refuses to start.

use std::path::PathBuf;

use rakazo_core::js::{parse_number, safe_integer, trim};
use rakazo_core::paths;
use rakazo_core::secrets::{Secret, supervisor_token};

use crate::computer::gpu::Gpu;
use crate::computer::limits::{self, Limits};
use crate::computer::mounts::{self, Mount};
use crate::computer::{image, proxy, subnets};
use crate::desktop::max_screens;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

const MIB: u64 = 1024 * 1024;
const DEFAULT_UPLOAD_MIB: u64 = 100;
const DEFAULT_COMMAND_TIMEOUT_MS: u64 = 5 * 60_000;
const MAX_COMMAND_TIMEOUT_MS: u64 = 60 * 60_000;

/// How screens are reached: a port on this host, the shared Compose network, or each computer's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScreenNetwork {
    Published,
    Internal,
    Isolated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgressSetting {
    Open,
    Restricted,
    /// Restricted once the host's firewall rules are found, open until then.
    Auto,
}

impl EgressSetting {
    pub fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Restricted => "restricted",
            Self::Auto => "auto",
        }
    }
}

pub struct Settings {
    pub image: String,
    pub image_context: PathBuf,
    pub data_dir: String,
    pub token: Secret,
    pub screen_network: ScreenNetwork,
    pub screen_host: String,
    pub egress: EgressSetting,
    pub dns: Vec<String>,
    pub subnets: subnets::Range,
    pub compute_gpus: Option<i64>,
    pub pac_url: Option<String>,
    pub mounts: Vec<Mount>,
    /// The setting itself: Docker resolves the node anew on every start, so it is checked again.
    pub gpu: Option<String>,
    pub screen_limit: u32,
    /// Most computers a Space may have, or why the setting is wrong. Only a new computer needs it.
    pub space_limit: Result<Option<u64>, String>,
    pub limits: Limits,
    /// Docker Desktop hosts cannot reach a container's address, so control uses a published port.
    pub control_via_loopback: bool,
    pub max_file_content: usize,
    pub command_timeout_ms: u64,
    pub browser_upload_max_bytes: Option<String>,
    /// This container's ID, when the supervisor runs in one.
    pub hostname: Option<String>,
}

fn screen_network(value: Option<String>) -> Result<ScreenNetwork, String> {
    match value.as_deref().unwrap_or_default() {
        "" | "published" => Ok(ScreenNetwork::Published),
        "internal" => Ok(ScreenNetwork::Internal),
        "isolated" => Ok(ScreenNetwork::Isolated),
        other => Err(format!("Unsupported SANDBOX_SCREEN_NETWORK value: {other}")),
    }
}

fn egress(value: Option<String>) -> Result<EgressSetting, String> {
    match value.as_deref().unwrap_or_default() {
        "open" => Ok(EgressSetting::Open),
        "restricted" => Ok(EgressSetting::Restricted),
        "auto" => Ok(EgressSetting::Auto),
        blank if trim(blank).is_empty() => Ok(EgressSetting::Open),
        other => Err(format!(
            "Unsupported SANDBOX_COMPUTER_EGRESS value: {other}"
        )),
    }
}

/// Characters of base64 a file write may carry: the configured upload size, and at least what the
/// product writes itself.
fn max_file_content(value: Option<String>) -> Result<usize, String> {
    let value = value.unwrap_or_default();
    let value = trim(&value);
    let digits = value.bytes().all(|digit| digit.is_ascii_digit());
    let size = if value.is_empty() {
        Some(DEFAULT_UPLOAD_MIB)
    } else {
        let size = parse_number(value)
            .filter(|_| digits)
            .and_then(safe_integer);
        size.and_then(|size| u64::try_from(size).ok())
            .filter(|size| (1..=(1 << 53) / (2 * MIB)).contains(size))
    };
    let refused =
        "MAX_UPLOAD_SIZE_MB must be a positive integer number of MiB within the safe byte range";
    let bytes = size.ok_or(refused)? * MIB;
    let content = (bytes.div_ceil(3) * 4).max(16 * MIB);
    usize::try_from(content).map_err(|_| refused.into())
}

fn command_timeout_ms(value: Option<String>) -> u64 {
    let asked = value.as_deref().and_then(parse_number).unwrap_or(0.0);
    #[allow(clippy::cast_precision_loss)]
    if asked.is_finite() && asked > MAX_COMMAND_TIMEOUT_MS as f64 {
        return MAX_COMMAND_TIMEOUT_MS;
    }
    let asked = safe_integer(asked).and_then(|asked| u64::try_from(asked).ok());
    asked
        .filter(|asked| *asked > 0)
        .unwrap_or(DEFAULT_COMMAND_TIMEOUT_MS)
}

impl Settings {
    /// `root` is the repository's folder, which relative defaults start from.
    pub fn load(env: Env, root: &str) -> Result<Self, String> {
        let path = |name: &str, default: &str| {
            paths::resolve(root, env(name).as_deref().unwrap_or(default))
        };
        let data_dir = path("DATA_DIR", "./data");
        let socket = crate::docker::socket_path(env);
        let protected = [data_dir.as_str(), socket.as_deref().unwrap_or_default()];
        let token = supervisor_token(env)?;
        let screen_network = screen_network(env("SANDBOX_SCREEN_NETWORK"))?;
        let egress = egress(env("SANDBOX_COMPUTER_EGRESS"))?;
        let dns = proxy::dns(env("SANDBOX_COMPUTER_DNS").as_deref())?;
        let subnets = subnets::Range::from_setting(env("SANDBOX_COMPUTER_SUBNETS").as_deref())?;
        let compute_gpus = limits::compute_gpus(env("SANDBOX_COMPUTER_COMPUTE_GPUS").as_deref())?;
        let pac_url = proxy::pac_url(env("SANDBOX_COMPUTER_BROWSER_PROXY_PAC_URL").as_deref())?;
        let mounts = mounts::from_setting(env("SANDBOX_COMPUTER_MOUNTS").as_deref(), &protected)?;
        // Docker follows links in a source, so where one points is checked too.
        let real = mounts.iter().map(|mount| {
            let real = std::fs::canonicalize(&mount.source).ok();
            let real = real.and_then(|real| real.into_os_string().into_string().ok());
            real.unwrap_or_else(|| mount.source.clone())
        });
        let real: Vec<String> = real.collect();
        mounts::check_sources(real.iter().map(String::as_str), &protected)?;
        let gpu = env("SANDBOX_COMPUTER_GPU");
        // A node the supervisor cannot see or verify stops it here.
        Gpu::from_setting(gpu.as_deref())?;
        let name = "SANDBOX_TEAM_SCREEN_LIMIT";
        let screens = limits::count(name, env(name).as_deref())?;
        let screens = screens.and_then(|limit| u32::try_from(limit).ok());
        let max_file_content = max_file_content(env("MAX_UPLOAD_SIZE_MB"))?;
        let name = "SANDBOX_MAX_COMPUTERS_PER_SPACE";
        let space_limit = limits::count(name, env(name).as_deref());
        Ok(Self {
            image: image::name(
                env("RAKAZO_COMPUTER_IMAGE").as_deref(),
                env("RAKAZO_COMPUTER_IMAGE_TAG").as_deref(),
            ),
            image_context: path("RAKAZO_COMPUTER_CONTEXT", "infra/sandboxes/computer").into(),
            data_dir,
            token,
            screen_network,
            screen_host: env("SANDBOX_SCREEN_HOST").unwrap_or_else(|| "127.0.0.1".into()),
            egress,
            dns,
            subnets,
            compute_gpus,
            pac_url,
            mounts,
            gpu,
            screen_limit: screens.unwrap_or(max_screens()).min(max_screens()),
            space_limit,
            limits: Limits::from_env(env)?,
            control_via_loopback: env("SANDBOX_CONTROL_VIA_LOOPBACK").as_deref() == Some("true"),
            max_file_content,
            command_timeout_ms: command_timeout_ms(env("SANDBOX_COMMAND_TIMEOUT_MS")),
            browser_upload_max_bytes: env("RAKAZO_BROWSER_UPLOAD_MAX_BYTES"),
            hostname: env("HOSTNAME").filter(|name| !name.is_empty()),
        })
    }

    /// The time a command gets: what was asked for when that is allowed, the deployment's otherwise.
    pub fn command_timeout(&self, asked: Option<i64>) -> u64 {
        asked
            .and_then(|asked| u64::try_from(asked).ok())
            .filter(|asked| (1..=MAX_COMMAND_TIMEOUT_MS).contains(asked))
            .unwrap_or(self.command_timeout_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(pairs: &[(&str, &str)]) -> Result<Settings, String> {
        let env = |name: &str| {
            let given = pairs.iter().find(|(key, _)| *key == name);
            given
                .map(|(_, value)| (*value).to_owned())
                .or_else(|| (name == "NODE_ENV").then(|| "test".to_owned()))
        };
        Settings::load(&env, "/srv/app")
    }

    #[test]
    fn has_the_defaults_and_refuses_what_it_cannot_use() {
        let settings = load(&[]).unwrap();
        assert_eq!(settings.data_dir, "/srv/app/data");
        assert_eq!(settings.max_file_content, 139_810_136);
        assert_eq!(settings.screen_limit, 56_314);
        assert_eq!(settings.space_limit, Ok(None));
        assert_eq!(settings.command_timeout(Some(3_600_001)), 300_000);
        assert_eq!(settings.command_timeout(Some(1_000)), 1_000);
        let settings = load(&[
            ("SANDBOX_COMMAND_TIMEOUT_MS", "9e9"),
            ("SANDBOX_MAX_COMPUTERS_PER_SPACE", "x"),
            ("MAX_UPLOAD_SIZE_MB", "1"),
            ("SANDBOX_TEAM_SCREEN_LIMIT", "3"),
        ]);
        let settings = settings.unwrap();
        assert_eq!(settings.command_timeout(None), 3_600_000);
        assert!(settings.space_limit.is_err());
        assert_eq!(settings.max_file_content, 16 * 1024 * 1024);
        assert_eq!(settings.screen_limit, 3);
        for refused in [
            ("SANDBOX_SCREEN_NETWORK", "open"),
            ("SANDBOX_COMPUTER_EGRESS", "closed"),
            ("MAX_UPLOAD_SIZE_MB", "1.5"),
            ("MAX_UPLOAD_SIZE_MB", "0"),
            ("SANDBOX_COMPUTER_MOUNTS", "/srv/app/data:/mnt/a"),
            ("SANDBOX_COMPUTER_MOUNTS", "/var/run/docker.sock:/mnt/a"),
        ] {
            assert!(load(&[refused]).is_err(), "{refused:?}");
        }
    }
}
