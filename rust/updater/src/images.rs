//! Names and tags of images, and the releases they are built from.

use rakazo_core::failure::Failure;
use rakazo_core::js::is_space;

/// The repository whose workflow publishes the images.
pub const OFFICIAL_SERVER_IMAGE: &str = "ghcr.io/elie222/rakazo/app";
pub const OFFICIAL_COMPUTER_IMAGE: &str = "ghcr.io/elie222/rakazo/computer";
/// The tag of a deployment that never updated: no registry has it, so Compose builds it.
pub const DEFAULT_IMAGE_TAG: &str = "local";

fn is_word(text: &str, inner: &[u8]) -> bool {
    let word = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    // Single separators, each between two words.
    let mut before = false;
    for byte in text.bytes() {
        let own = word(byte);
        if !own && !(before && inner.contains(&byte)) {
            return false;
        }
        before = own;
    }
    before
}

pub fn is_tag(tag: &str) -> bool {
    let word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    tag.len() <= 128
        && tag.bytes().next().is_some_and(word)
        && tag.bytes().all(|byte| word(byte) || b".-".contains(&byte))
}

fn is_host(text: &str) -> bool {
    let (host, port) = match text.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (text, None),
    };
    is_word(host, b".-")
        && port.is_none_or(|port| {
            (1..=5).contains(&port.len()) && port.bytes().all(|byte| byte.is_ascii_digit())
        })
}

pub fn is_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 200 {
        return false;
    }
    let path = match name.split_once('/') {
        Some((host, path)) if host.contains(['.', ':']) => {
            if !is_host(host) {
                return false;
            }
            path
        }
        _ => name,
    };
    path.split('/').all(|segment| is_word(segment, b"._-"))
}

/// `name:tag`, when both are usable.
pub fn reference(name: &str, tag: &str) -> Result<String, Failure> {
    if !is_name(name) {
        return Err(Failure::new(format!(
            "Refusing an unusable image name: {name}"
        )));
    }
    if !is_tag(tag) {
        return Err(Failure::new(format!(
            "Refusing an unusable image tag: {tag}"
        )));
    }
    Ok(format!("{name}:{tag}"))
}

fn is_lower_hex(text: &str) -> bool {
    text.bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Whether text is a whole commit as git prints it.
fn is_resolved(commit: &str) -> bool {
    (40..=64).contains(&commit.len()) && is_lower_hex(commit)
}

/// The tag of an image built on this host. No registry can serve it, so no pull replaces it.
pub fn local_tag(commit: &str) -> Result<String, Failure> {
    if !is_resolved(commit) {
        return Err(Failure::new("A fork build needs a resolved commit to tag."));
    }
    Ok(format!("local-{commit}"))
}

/// The tag the publishing workflow gives the image of a commit.
pub fn commit_tag(commit: &str) -> Result<String, Failure> {
    if !is_resolved(commit) {
        return Err(Failure::new("A commit tag needs a resolved commit."));
    }
    Ok(format!("sha-{commit}"))
}

/// Whether a tag is one the publishing workflow gives.
pub fn is_commit_tag(tag: &str) -> bool {
    tag.strip_prefix("sha-")
        .is_some_and(|commit| commit.len() == 40 && is_lower_hex(commit))
}

/// The digest in an image's ID.
pub fn image_digest(id: &str) -> Option<&str> {
    id.strip_prefix("sha256:")
        .filter(|digest| digest.len() == 64 && is_lower_hex(digest))
}

pub fn is_digest(text: &str) -> bool {
    text.len() == 64 && is_lower_hex(text)
}

pub fn is_container_id(text: &str) -> bool {
    (12..=64).contains(&text.len()) && is_lower_hex(text)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    /// The commit behind the tag, never the ID of the tag itself.
    pub commit: String,
}

/// The releases `git ls-remote --tags` lists. An annotated tag has two lines, and the one that ends
/// in `^{}` names its commit.
pub fn releases(listed: &str) -> Vec<Release> {
    let mut found: Vec<(Release, bool)> = Vec::new();
    for line in listed.split('\n') {
        let mut words = line.split(is_space).filter(|word| !word.is_empty());
        let (Some(commit), Some(name)) = (words.next(), words.next()) else {
            continue;
        };
        let Some(name) = name.strip_prefix("refs/tags/") else {
            continue;
        };
        let peeled = name.ends_with("^{}");
        let tag = name.strip_suffix("^{}").unwrap_or(name);
        if !is_resolved(commit) || !is_tag(tag) {
            continue;
        }
        match found.iter_mut().find(|(release, _)| release.tag == tag) {
            Some((release, known)) => {
                if peeled || !*known {
                    commit.clone_into(&mut release.commit);
                }
                *known |= peeled;
            }
            None => {
                let release = Release {
                    tag: tag.to_owned(),
                    commit: commit.to_owned(),
                };
                found.push((release, peeled));
            }
        }
    }
    found.into_iter().map(|(release, _)| release).collect()
}

/// The numbers of a stable version tag. A pre-release has none: an update never moves to one.
fn version(tag: &str) -> Option<[f64; 3]> {
    let mut parts = tag.strip_prefix('v')?.split('.');
    let mut number = || {
        let part = parts.next()?;
        let digits = !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
        digits.then(|| part.parse().ok())?
    };
    let version = [number()?, number()?, number()?];
    parts.next().is_none().then_some(version)
}

/// The newest stable release.
pub fn latest<'r>(releases: impl IntoIterator<Item = &'r Release>) -> Option<&'r Release> {
    let mut best: Option<([f64; 3], &Release)> = None;
    for release in releases {
        let Some(version) = version(&release.tag) else {
            continue;
        };
        if best.is_none_or(|(newest, _)| version > newest) {
            best = Some((version, release));
        }
    }
    best.map(|(_, release)| release)
}
