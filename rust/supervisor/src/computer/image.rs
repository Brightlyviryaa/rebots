//! The computer image: which one, and that it is there before a computer starts.

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use bytes::Bytes;
use flate2::Compression;
use flate2::write::GzEncoder;
use rakazo_core::failure::Failure;
use rakazo_core::js::{parse_json, trim};
use rakazo_core::logging::Logger;
use regex::Regex;
use serde_json::Value;

use super::text;
use crate::docker::{Docker, Lines};

/// A pull or build that sends nothing for this long has stalled; a slow one keeps reporting.
const PROGRESS_IDLE: Duration = Duration::from_secs(10 * 60);

/// Compose appends the tag the same way, so a supervisor started outside it pulls the same
/// published image. A name that already carries a tag or digest is used as is.
pub fn name(image: Option<&str>, tag: Option<&str>) -> String {
    let name = trim(image.unwrap_or_default());
    if name.is_empty() {
        return "rakazo/computer:local".into();
    }
    let tag = trim(tag.unwrap_or_default());
    let last = name.rsplit('/').next().unwrap_or(name);
    if tag.is_empty() || name.contains('@') || last.contains(':') {
        return name.to_owned();
    }
    format!("{name}:{tag}")
}

/// Docker's rule for a name that carries its registry. Only such names are pulled, never one Docker
/// would look up on Docker Hub, where anyone could register `rakazo/computer`.
fn names_registry(image: &str) -> bool {
    let Some((host, _)) = image.split_once('/') else {
        return false;
    };
    host == "localhost" || host.contains(|c: char| c == '.' || c == ':' || c.is_ascii_uppercase())
}

/// Every build path tags the stock image `rakazo/computer`. Any other name may be a custom build,
/// which a stock build must not replace.
fn is_stock(image: &str) -> bool {
    static STOCK: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"^rakazo/computer(:[0-9A-Za-z_][0-9A-Za-z_.-]*)?$").ok());
    STOCK.as_ref().is_some_and(|stock| stock.is_match(image))
}

/// The files the image is built from, or nothing when one cannot be read.
fn context(folder: &Path) -> std::io::Result<Bytes> {
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    archive.mode(tar::HeaderMode::Deterministic);
    for name in &crate::generated::computer().context_files {
        archive.append_path_with_name(folder.join(name), name)?;
    }
    Ok(archive.into_inner()?.finish()?.into())
}

fn reported_error(line: &[u8]) -> Option<String> {
    let event = parse_json(std::str::from_utf8(line).ok()?).ok()?;
    let said = |pointer| text(&event, pointer).filter(|said| !said.is_empty());
    let said = said("/errorDetail/message").or_else(|| said("/error"));
    said.map(str::to_owned)
}

/// Docker reports a failed pull or build as a line, not as a failed answer.
async fn follow(start: impl Future<Output = Result<Lines, Failure>>) -> Result<(), Failure> {
    let stalled = || Failure::new("Docker sent no progress for 10 minutes");
    let mut lines = tokio::time::timeout(PROGRESS_IDLE, start)
        .await
        .map_err(|_| stalled())??;
    while let Some(line) = lines.next(Some(PROGRESS_IDLE)).await? {
        let line = line.ok_or_else(stalled)?;
        if let Some(error) = reported_error(&line) {
            return Err(Failure::new(error));
        }
    }
    Ok(())
}

/// Makes sure the image exists, pulling or building it when it is gone. Docker's own reason can
/// name registry hosts and signed URLs, so it goes to the log and the caller gets a plain one.
pub async fn provide(
    docker: &Docker,
    image: &str,
    folder: PathBuf,
    log: &Logger,
) -> Result<(), Failure> {
    let named = [("container.image.name", Value::from(image))];
    match docker.image(image).await {
        Ok(_) => return Ok(()),
        Err(error) if error.status == Some(404) => {}
        Err(error) => {
            log.error("computer image check failed", &error, &named);
            return Err(Failure::new(format!(
                "Could not check {image}; see the supervisor log."
            )));
        }
    }
    let (done, message, refusal) = if names_registry(image) {
        (
            follow(docker.pull(image)).await,
            "computer image pull failed",
            format!(
                "Could not pull {image}; run docker pull on the Docker host. See the supervisor log."
            ),
        )
    } else {
        let packed = match is_stock(image) {
            true => tokio::task::spawn_blocking(move || context(&folder))
                .await
                .ok(),
            false => None,
        };
        let Some(Ok(packed)) = packed else {
            return Err(Failure::new(format!(
                "Missing {image}. Build it with: docker build -t {image} infra/sandboxes/computer"
            )));
        };
        (
            follow(docker.build(image, packed)).await,
            "computer image build failed",
            format!(
                "Could not build {image} from infra/sandboxes/computer; see the supervisor log."
            ),
        )
    };
    let made = match done {
        Ok(()) => docker.image(image).await.map(drop),
        Err(error) => Err(error),
    };
    made.map_err(|error| {
        log.error(message, &error, &named);
        Failure::new(refusal)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_image_as_compose_does() {
        let named = |image, tag| name(Some(image), Some(tag));
        assert_eq!(name(None, Some("v1")), "rakazo/computer:local");
        assert_eq!(named("ghcr.io/a/b", "v1"), "ghcr.io/a/b:v1");
        assert_eq!(named("host:5000/b", "v1"), "host:5000/b:v1");
        assert_eq!(named("a/b:v2", "v1"), "a/b:v2");
        assert_eq!(named("a/b@sha256:0", "v1"), "a/b@sha256:0");
        assert_eq!(named(" a/b ", " "), "a/b");
    }

    #[test]
    fn never_pulls_from_docker_hub_or_replaces_a_custom_image() {
        for image in ["ghcr.io/a/b", "localhost/b", "h:5000/b", "Host/b"] {
            assert!(names_registry(image) && !is_stock(image), "{image}");
        }
        for image in ["rakazo/computer", "rakazo/computer:local"] {
            assert!(!names_registry(image) && is_stock(image), "{image}");
        }
        for image in ["rakazo/computer-brave", "rakazo/computer:-x", "own"] {
            assert!(!names_registry(image) && !is_stock(image), "{image}");
        }
    }

    #[test]
    fn packs_the_whole_context_or_nothing() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../infra/sandboxes/computer");
        let packed = context(&folder).unwrap();
        let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(&packed[..]));
        let names: Vec<String> = archive
            .entries()
            .unwrap()
            .map(|entry| entry.unwrap().path().unwrap().display().to_string())
            .collect();
        assert_eq!(names, crate::generated::computer().context_files);
        assert!(context(tempfile::tempdir().unwrap().path()).is_err());
    }
}
