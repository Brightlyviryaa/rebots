//! The server's environment, read once. Anything invalid refuses to start.

use std::path::PathBuf;
use std::time::Duration;

use http::HeaderValue;
use url::Url;

use crate::policy::{self, Extensions};
use rakazo_core::logging::Logger;
use rakazo_core::secrets::{Secret, screen_proxy_secret};

pub struct Settings {
    pub log: Logger,
    pub api: ApiTarget,
    pub allowed_hosts: Vec<String>,
    pub screen_proxy_secret: Secret,
    pub asset_delay: Option<Duration>,
    pub stack_token: Secret,
    pub theme_file: Option<PathBuf>,
    pub public_origin: Option<String>,
    pub image_tag: String,
    pub policies: Policies,
}

pub struct Policies {
    pub app: HeaderValue,
    pub viewer: HeaderValue,
    pub screen: HeaderValue,
    pub runtime: HeaderValue,
}

/// Where the API is; only the origin of `API_PROXY_TARGET` counts.
#[derive(Clone)]
pub struct ApiTarget {
    pub scheme: http::uri::Scheme,
    pub authority: http::uri::Authority,
}

impl ApiTarget {
    fn parse(value: &str) -> Result<Self, String> {
        let invalid = || "API_PROXY_TARGET must be an http or https URL".to_owned();
        let url = Url::parse(value).map_err(|_| invalid())?;
        let scheme = match url.scheme() {
            "http" => http::uri::Scheme::HTTP,
            "https" => http::uri::Scheme::HTTPS,
            _ => return Err(invalid()),
        };
        let host = url.host_str().ok_or_else(invalid)?;
        let authority = match url.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };
        Ok(Self {
            scheme,
            authority: authority.parse().map_err(|_| invalid())?,
        })
    }
}

/// The address link crawlers reach the app at. A loopback host has none, and a public host is
/// served over TLS.
fn public_origin(host: Option<&str>) -> Result<Option<String>, String> {
    let Some(host) = host.filter(|host| !host.is_empty()) else {
        return Ok(None);
    };
    let url = Url::parse(&format!("https://{host}"))
        .map_err(|_| "RAKAZO_HOST must be a host name".to_owned())?;
    let loopback = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    Ok((!loopback).then(|| url.origin().ascii_serialization()))
}

impl Settings {
    pub fn load(env: &dyn Fn(&str) -> Option<String>, log: Logger) -> Result<Self, String> {
        let host = env("RAKAZO_HOST");
        let mut allowed_hosts = vec![host.clone().unwrap_or_else(|| "localhost".into())];
        allowed_hosts.extend(
            env("RAKAZO_ALLOWED_HOSTS")
                .unwrap_or_default()
                .split(',')
                .map(str::trim)
                .filter(|entry| !entry.is_empty())
                .map(str::to_owned),
        );
        let sources = |name: &str| policy::parse_sources(name, env(name).as_deref());
        let app = policy::app_policy(&Extensions {
            script_src: sources("RAKAZO_CSP_SCRIPT_SRC")?,
            connect_src: sources("RAKAZO_CSP_CONNECT_SRC")?,
            crisp: policy::crisp_enabled(env("CRISP_WEBSITE_ID").as_deref())?,
        });
        let fixed = policy::fixed_policies()?;
        let header =
            |policy: &str| HeaderValue::from_str(policy).map_err(|error| error.to_string());
        Ok(Self {
            log,
            api: ApiTarget::parse(
                &env("API_PROXY_TARGET").unwrap_or_else(|| "http://127.0.0.1:3100".into()),
            )?,
            allowed_hosts,
            screen_proxy_secret: screen_proxy_secret(env)?,
            asset_delay: env("RAKAZO_PERFORMANCE_ASSET_DELAY_MS")
                .and_then(|value| value.trim().parse::<f64>().ok())
                .filter(|delay| *delay > 0.0)
                .and_then(|delay| Duration::try_from_secs_f64(delay / 1_000.0).ok()),
            stack_token: Secret::new(env("RAKAZO_DESKTOP_STACK_TOKEN").unwrap_or_default()),
            theme_file: env("RAKAZO_THEME")
                .filter(|file| !file.is_empty())
                .map(PathBuf::from),
            public_origin: public_origin(host.as_deref())?,
            image_tag: env("RAKAZO_IMAGE_TAG").unwrap_or_else(|| "edge".into()),
            policies: Policies {
                app: header(&app)?,
                viewer: header(&fixed.viewer)?,
                screen: header(&fixed.screen)?,
                runtime: header(&fixed.runtime)?,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_a_public_origin_only_for_a_host_crawlers_reach() {
        assert_eq!(
            public_origin(Some("app.example")).unwrap().as_deref(),
            Some("https://app.example")
        );
        assert_eq!(
            public_origin(Some("app.example:8443")).unwrap().as_deref(),
            Some("https://app.example:8443")
        );
        for host in [
            None,
            Some(""),
            Some("localhost:5173"),
            Some("127.0.0.1"),
            Some("[::1]"),
        ] {
            assert_eq!(public_origin(host).unwrap(), None);
        }
        assert!(public_origin(Some("bad host")).is_err());
    }
}
