//! Where a plugin comes from. Mirrors `packages/adapters/src/integrations/plugin-source.ts`.

use rakazo_core::js::{is_space, length, trim};
use url::Url;

#[derive(Debug, PartialEq)]
pub struct Source {
    /// The repository.
    pub git: String,
    pub reference: Option<String>,
    /// The folder of the repository the plugin is in.
    pub folder: Option<String>,
}

const NO_URL: &str = "Plugin source must be an HTTPS git URL";

fn holds_control(text: &str) -> bool {
    text.chars().any(|one| one.is_ascii_control())
}

/// Refuses a path that leaves the plugin's folder.
pub fn check_path(path: &str) -> Result<(), &'static str> {
    let leaves = |part: &str| part.is_empty() || part == "." || part == "..";
    let is_odd = path.contains(['\\', '%', '#', '?']) || holds_control(path);
    if is_odd || path.split('/').any(leaves) {
        return Err("Plugin paths must stay inside the plugin directory");
    }
    Ok(())
}

fn is_name(part: &str) -> bool {
    let known = |one: char| one.is_ascii_alphanumeric() || matches!(one, '_' | '.' | '-');
    !part.is_empty() && part != "." && part != ".." && part.chars().all(known)
}

impl Source {
    /// Reads `https://host/owner/repo[.git][@ref][#folder]`, and GitHub's own `/tree/ref/folder`
    /// where the ref is one segment.
    pub fn parse(source: &str) -> Result<Self, &'static str> {
        let source = trim(source);
        if source.is_empty() || length(source) > 2048 {
            return Err(NO_URL);
        }
        let mut url = Url::parse(source).map_err(|_| NO_URL)?;
        if url.scheme() != "https" {
            return Err("Plugin source must use HTTPS");
        }
        if !url.username().is_empty() || url.password().is_some_and(|word| !word.is_empty()) {
            return Err("Plugin source must not contain credentials");
        }
        if url.query().is_some_and(|query| !query.is_empty()) || url.port().is_some() {
            return Err("Plugin source must not contain a query or custom port");
        }
        let is_github = url.host_str() == Some("github.com");
        let folder = url.fragment().filter(|folder| !folder.is_empty());
        let mut folder = folder.map(str::to_owned);
        url.set_fragment(None);
        let path = url.path();
        let path = path.strip_suffix('/').unwrap_or(path);
        let (path, reference) = match path.split_once('@') {
            Some((path, reference)) => (path, Some(reference)),
            None => (path, None),
        };
        let mut reference = reference.map(str::to_owned);
        let path = path.strip_prefix('/').unwrap_or_default();
        let mut parts = path.splitn(5, '/');
        let (owner, name) = (parts.next(), parts.next());
        let further = (parts.next(), parts.next(), parts.next());
        let (owner, name) = match (owner, name, further) {
            (Some(owner), Some(name), (None, ..)) => (owner, name),
            (Some(owner), Some(name), (Some("tree"), Some(branch), rest))
                if is_github && !branch.is_empty() && rest != Some("") =>
            {
                reference.get_or_insert_with(|| branch.to_owned());
                folder = folder.or_else(|| rest.map(str::to_owned));
                (owner, name)
            }
            _ => ("", ""),
        };
        let name = name.strip_suffix(".git").unwrap_or(name);
        if !is_name(owner) || !is_name(name) {
            return Err("Plugin source must identify an owner and repository");
        }
        if reference.as_ref().is_some_and(|reference| {
            let is_odd = |one: char| matches!(one, '%' | '#' | '?' | '\\') || is_space(one);
            reference.is_empty()
                || length(reference) > 200
                || reference.contains("..")
                || reference.contains(is_odd)
                || holds_control(reference)
        }) {
            return Err("Plugin ref is invalid");
        }
        if let Some(folder) = &folder {
            check_path(folder)?;
        }
        let path = format!("/{owner}/{name}");
        let path = if is_github { path.to_lowercase() } else { path };
        url.set_path(&path);
        let git = String::from(url);
        Ok(Self {
            git: git.strip_suffix('/').unwrap_or(&git).to_owned(),
            reference,
            folder,
        })
    }

    /// It as an address that `parse` reads, at this version.
    pub fn address(&self, reference: Option<&str>) -> String {
        let reference = reference.map(|reference| format!("@{reference}"));
        let folder = self.folder.as_ref().map(|folder| format!("#{folder}"));
        let (reference, folder) = (reference.unwrap_or_default(), folder.unwrap_or_default());
        format!("{}{reference}{folder}", self.git)
    }

    /// The page on which a person can look at it.
    pub fn page(&self) -> String {
        let Self {
            git,
            reference,
            folder,
        } = self;
        if reference.is_none() && folder.is_none() {
            return git.clone();
        }
        let reference = reference.as_deref().unwrap_or("HEAD");
        let folder = folder.as_ref().map(|folder| format!("/{folder}"));
        format!("{git}/tree/{reference}{}", folder.unwrap_or_default())
    }
}
