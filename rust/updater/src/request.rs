//! What a caller may ask to update to. The updater holds the Docker socket, so it checks everything
//! itself, whatever the API checked before.

use rakazo_core::failure::Failure;
use rakazo_core::js::{is_space, length, trim};
use serde_json::Value;
use url::Url;

use crate::refused;

pub const OFFICIAL_REPO_URL: &str = "https://github.com/elie222/rakazo";
/// The official repository's addresses: GitHub forwards one to the other.
const OFFICIAL: [&str; 2] = ["github.com/elie222/rakazo", "github.com/rakazobot/rakazo"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Channel {
    Main,
    Stable,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub repo_url: String,
    pub branch: String,
    pub official: bool,
    pub channel: Channel,
}

/// Spaces and control characters are how a second argument gets into a command.
fn has_unsafe_character(text: &str) -> bool {
    text.chars()
        .any(|character| character <= ' ' || character == '\u{7f}')
}

fn is_safe(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// `user@host:path`, as ssh remotes are often written.
fn scp_parts(text: &str) -> Option<(&str, &str, &str)> {
    let (user, rest) = text.split_once('@')?;
    let (host, path) = rest.split_once(':')?;
    let whole = is_safe(user) && is_safe(host) && !path.is_empty() && !path.contains(':');
    whole.then_some((user, host, path))
}

fn repo_path(raw: &str) -> Result<String, &'static str> {
    let segments: Vec<&str> = raw.split('/').filter(|part| !part.is_empty()).collect();
    let fine = |part: &&str| is_safe(part) && *part != "." && *part != "..";
    if segments.len() < 2 || !segments.iter().all(fine) {
        return Err("That does not look like a git repository path.");
    }
    Ok(segments.join("/"))
}

/// A custom repository is code this server will run, so only plain https and ssh addresses are
/// taken. Anything that could be read as an option of git, a local path or a plaintext transport is
/// refused and never turned into something plausible.
pub fn repo_url(input: &str) -> Result<String, &'static str> {
    let text = trim(input);
    if text.is_empty() {
        return Err("A repository URL is required.");
    }
    if length(text) > 400 {
        return Err("That repository URL is too long.");
    }
    if has_unsafe_character(text) {
        return Err("A repository URL cannot contain spaces or control characters.");
    }
    if text.starts_with('-') {
        return Err("A repository URL cannot start with a dash.");
    }
    if let Some((user, host, path)) = scp_parts(text) {
        return Ok(format!("{user}@{host}:{}", repo_path(path)?));
    }
    let url = Url::parse(text).map_err(|_| "Enter an https:// or ssh:// git URL.")?;
    let scheme = url.scheme();
    if scheme != "https" && scheme != "ssh" {
        return Err("Only https:// and ssh:// git remotes are allowed.");
    }
    let host = url.host_str().unwrap_or_default();
    if host.is_empty() {
        return Err("That URL has no host.");
    }
    let user = url.username();
    let password = url.password().unwrap_or_default();
    if !password.is_empty() || (scheme == "https" && !user.is_empty()) {
        return Err("Do not put credentials in the repository URL.");
    }
    if !user.is_empty() && !is_safe(user) {
        return Err("That SSH username has unsupported characters.");
    }
    let extra = [url.query(), url.fragment()];
    if extra.into_iter().flatten().any(|part| !part.is_empty()) {
        return Err("A repository URL cannot carry a query string or fragment.");
    }
    let path = repo_path(url.path())?;
    let at = if user.is_empty() { "" } else { "@" };
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    Ok(format!("{scheme}://{user}{at}{host}{port}/{path}"))
}

/// `github.com/owner/name` for every spelling of the same remote.
pub fn repo_identity(url: &str) -> Option<String> {
    let url = repo_url(url).ok()?;
    let parsed;
    let (host, path) = match scp_parts(&url) {
        Some((_, host, path)) => (host, path),
        None => {
            parsed = Url::parse(&url).ok()?;
            (parsed.host_str()?, parsed.path().trim_start_matches('/'))
        }
    };
    let identity = format!("{host}/{path}").to_lowercase();
    Some(
        identity
            .strip_suffix(".git")
            .unwrap_or(&identity)
            .to_owned(),
    )
}

pub fn branch(input: &str) -> Result<String, &'static str> {
    const REJECTED: &str = "That branch name has characters git rejects.";
    let branch = trim(input);
    if branch.is_empty() {
        return Err("A branch name is required.");
    }
    if length(branch) > 200 {
        return Err("That branch name is too long.");
    }
    let rejected = |character: char| is_space(character) || "~^:?*[\\".contains(character);
    if has_unsafe_character(branch) || branch.contains(rejected) {
        return Err(REJECTED);
    }
    if branch.starts_with('-') {
        return Err("A branch name cannot start with a dash.");
    }
    let component =
        |part: &str| part.is_empty() || part.starts_with('.') || part.ends_with(".lock");
    if branch == "@"
        || branch.contains("..")
        || branch.contains("@{")
        || branch.ends_with('.')
        || branch.split('/').any(component)
    {
        return Err(REJECTED);
    }
    Ok(branch.to_owned())
}

/// Whether text is a whole commit.
pub fn is_commit(text: &str) -> bool {
    let text = trim(text);
    matches!(text.len(), 40 | 64) && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

impl Request {
    pub fn parse(body: &Value) -> Result<Self, Failure> {
        let text = |name, missing| {
            let value = body.get(name).and_then(Value::as_str);
            value.ok_or_else(|| refused(missing))
        };
        let url = text("repoUrl", "A repository URL is required.")?;
        let name = text("branch", "A branch is required.")?;
        let channel = match body.get("channel").map(Value::as_str) {
            None | Some(Some("stable")) => Channel::Stable,
            Some(Some("main")) => Channel::Main,
            Some(_) => return Err(refused("Update channel must be \"main\" or \"stable\".")),
        };
        let repo_url = repo_url(url).map_err(refused)?;
        let branch = branch(name).map_err(refused)?;
        let identity = repo_identity(&repo_url);
        Ok(Self {
            official: identity.is_some_and(|identity| OFFICIAL.contains(&identity.as_str())),
            repo_url,
            branch,
            channel,
        })
    }

    /// What a scheduled update asks for. It has no choice of branch or channel.
    pub fn scheduled() -> Self {
        Self {
            repo_url: OFFICIAL_REPO_URL.into(),
            branch: "main".into(),
            official: true,
            channel: Channel::Stable,
        }
    }
}
