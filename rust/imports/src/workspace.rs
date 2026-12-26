//! Which files of a bot's workspace can be imported.

use rakazo_core::js::{length, trim};
use rakazo_core::messages::credentials::looks_like_one;
use rakazo_core::patterns::Pattern;

use crate::LONGEST_PATH;
use crate::folder::is_private;

/// Folders and files that hold settings, keys or what a system keeps.
fn is_of_system(name: &str) -> bool {
    const NAMES: [&str; 20] = [
        ".env",
        ".ssh",
        ".aws",
        ".gnupg",
        ".kube",
        ".docker",
        ".git",
        ".npmrc",
        ".netrc",
        ".pypirc",
        ".pgpass",
        ".htpasswd",
        ".dockercfg",
        ".git-credentials",
        ".config",
        ".credentials",
        ".secrets",
        ".browser-profiles",
        ".ds_store",
        "__macosx",
    ];
    let name = name.to_lowercase();
    NAMES.contains(&name.as_str()) || name.starts_with(".env.")
}

fn has_drive(path: &str) -> bool {
    let mut letters = path.chars();
    letters
        .next()
        .is_some_and(|letter| letter.is_ascii_alphabetic())
        && letters.next() == Some(':')
}

/// The path in the workspace, unless it leads out of it or to what belongs to the system.
pub fn safe(path: &str) -> Option<&str> {
    let path = trim(path);
    let is_plain = !path.is_empty()
        && length(path) <= LONGEST_PATH
        && !path.contains(['\0', '\\'])
        && !path.starts_with('.')
        && !has_drive(path);
    let mut names = path.split('/');
    let are_fine = names.all(|name| !matches!(name, "" | "." | "..") && !is_of_system(name));
    (is_plain && are_fine).then_some(path)
}

/// Whether the path names something that holds keys or private state.
pub fn holds_keys(path: &str) -> bool {
    static NAME: Pattern = Pattern::new(
        r"^(?:\.env(?:\..+)?|.*\.env|(?:auth(?:[-_]?profiles?)?|credentials?|secrets?|tokens?|api[-_]?keys?)\.(?:json|ya?ml|toml|txt|ini|cfg|conf|env)|service[-_]?account.*\.json|application_default_credentials\.json|id_(?:rsa|ed25519|ecdsa|dsa)(?:\.pub)?|\.(?:npmrc|netrc|pypirc|pgpass|htpasswd|dockercfg|git-credentials))$",
        "i",
    );
    static ENDING: Pattern = Pattern::new(
        r"\.(?:pem|key|p12|pfx|jks|keystore|kdbx|ovpn|crt|cer|der)$",
        "i",
    );
    let path = path.trim_start_matches('/');
    let name = path.rsplit('/').next().unwrap_or_default();
    is_private(path)
        || looks_like_one(path)
        || path.split('/').any(is_of_system)
        || NAME.is_in(name)
        || ENDING.is_in(name)
}
