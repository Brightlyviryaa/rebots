//! What the environment says about the deployment to update.

use std::time::Duration;

use rakazo_core::js::{parse_number, safe_integer, trim};
use rakazo_core::paths;
use rakazo_core::secrets::{Secret, updater_token};

use crate::env_file;
use crate::images::{OFFICIAL_COMPUTER_IMAGE, OFFICIAL_SERVER_IMAGE, is_name};

const DEFAULT_COMPOSE_FILE: &str = "infra/compose/docker-compose.prod.yml";
const DEFAULT_PROJECT: &str = "rakazo-prod";
/// The services every update makes anew. The updater is not one: it runs the update.
const SERVICES: [&str; 3] = ["api", "worker", "web"];
const UPDATER: &str = "updater";
const MAX_HOURS: i64 = 168;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

#[derive(Debug)]
pub struct Settings {
    /// Mounted where it is on the host, so Compose finds the same files.
    pub folder: String,
    pub compose_files: Vec<String>,
    pub services: Vec<String>,
    pub env_file: String,
    pub project: String,
    pub image: String,
    pub token: Secret,
    pub host: String,
    pub port: u16,
    /// How often to update by itself; zero never does.
    pub interval_hours: u64,
    pub schedule_refusal: Option<&'static str>,
}

fn is_service(name: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_alphanumeric();
    name.bytes().next().is_some_and(word)
        && name
            .bytes()
            .all(|byte| word(byte) || b"_.-".contains(&byte))
}

/// A name starting with a dash would be read as another option after `-p`.
fn is_project(name: &str) -> bool {
    name.len() <= 64 && is_service(name) && !name.contains('.')
}

fn list<'t>(text: &'t str, separator: &'t str) -> impl Iterator<Item = &'t str> {
    text.split(separator)
        .map(trim)
        .filter(|entry| !entry.is_empty())
}

impl Settings {
    pub fn load(env: Env) -> Result<Self, String> {
        let trimmed = |name| {
            let value = env(name).map(|value| trim(&value).to_owned());
            value.filter(|value| !value.is_empty())
        };
        let folder = trimmed("RAKAZO_DEPLOY_DIR")
            .filter(|folder| folder.starts_with('/'))
            .ok_or("Set RAKAZO_DEPLOY_DIR to the absolute path of the deployment directory.")?;
        let image = trimmed(env_file::IMAGE).unwrap_or_else(|| OFFICIAL_SERVER_IMAGE.into());
        if !is_name(&image) {
            return Err(format!("RAKAZO_IMAGE is not a usable image name: {image}"));
        }
        let separator = trimmed("COMPOSE_PATH_SEPARATOR").unwrap_or_else(|| ":".into());
        let files = trimmed("RAKAZO_COMPOSE_FILE").unwrap_or_else(|| DEFAULT_COMPOSE_FILE.into());
        let files: Vec<&str> = list(&files, &separator).collect();
        if files.is_empty() {
            return Err("RAKAZO_COMPOSE_FILE must name at least one Compose file.".into());
        }
        let outside =
            |file: &&str| file.starts_with('/') || file.split('/').any(|part| part == "..");
        if files.iter().any(outside) {
            return Err(
                "RAKAZO_COMPOSE_FILE must list paths inside the deployment directory.".into(),
            );
        }
        let mut services: Vec<String> = SERVICES.map(str::to_owned).into();
        let extra = env("RAKAZO_UPDATE_SERVICES").unwrap_or_default();
        for service in list(&extra, ",") {
            if !is_service(service) {
                return Err(format!(
                    "RAKAZO_UPDATE_SERVICES contains an unusable service name: {service}"
                ));
            }
            if service == UPDATER {
                return Err("RAKAZO_UPDATE_SERVICES must not contain the updater: it cannot recreate itself mid-update.".into());
            }
            if !SERVICES.contains(&service) {
                services.push(service.to_owned());
            }
        }
        let port = match env("RAKAZO_UPDATER_PORT") {
            None => Some(7092),
            Some(port) => parse_number(&port)
                .and_then(safe_integer)
                .and_then(|port| u16::try_from(port).ok())
                .filter(|port| *port > 0),
        };
        let port = port.ok_or("RAKAZO_UPDATER_PORT is not a port number.")?;
        let hours = trimmed("RAKAZO_AUTO_UPDATE_INTERVAL_HOURS").unwrap_or_else(|| "0".into());
        let hours = parse_number(&hours)
            .and_then(safe_integer)
            .filter(|hours| (0..=MAX_HOURS).contains(hours))
            .ok_or("RAKAZO_AUTO_UPDATE_INTERVAL_HOURS must be 0 (disabled) or 1–168.")?;
        let own_computer = services.iter().any(|service| service == "computer")
            && trimmed(env_file::COMPUTER_IMAGE)
                .is_some_and(|image| image != OFFICIAL_COMPUTER_IMAGE);
        let refused = hours > 0 && (image != OFFICIAL_SERVER_IMAGE || own_computer);
        let project = trimmed("COMPOSE_PROJECT_NAME")
            .or_else(|| trimmed("RAKAZO_COMPOSE_PROJECT_NAME"))
            .unwrap_or_else(|| DEFAULT_PROJECT.into());
        if !is_project(&project) {
            return Err(format!(
                "Refusing an unusable Compose project name: {project}"
            ));
        }
        Ok(Self {
            compose_files: files.iter().map(|file| paths::join(&[&folder, file])).collect(),
            services,
            env_file: paths::join(&[&folder, ".env"]),
            folder,
            project,
            image,
            token: updater_token(env)?,
            host: trimmed("RAKAZO_UPDATER_HOST").unwrap_or_else(|| "127.0.0.1".into()),
            port,
            interval_hours: if refused { 0 } else { hours.unsigned_abs() },
            schedule_refusal: refused.then_some("Scheduled updates require the official stable release images for the app and managed computer. Scheduling is disabled; manual controls remain available."),
        })
    }

    pub fn interval(&self) -> Duration {
        Duration::from_secs(self.interval_hours * 60 * 60)
    }

    pub fn updates(&self, service: &str) -> bool {
        self.services.iter().any(|own| own == service)
    }
}
