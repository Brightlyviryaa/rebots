//! Tool servers of another assistant. Keys are never imported: of headers and variables only the
//! names are kept.

use rakazo_contract::Contract;
use rakazo_contract::value::{Object, Value};
use rakazo_core::js;
use rakazo_core::patterns::Pattern;
use url::Url;

use crate::config::{items, text};
use crate::plan::{Need, Status, Warning};
use crate::text::is_word;

#[derive(Debug, Clone)]
pub struct Server {
    pub id: String,
    pub title: String,
    pub content: String,
    /// What the API takes for a new server.
    pub config: Value,
    pub warnings: Vec<Warning>,
    pub status: Status,
}

/// Settings that nothing here can stand for.
const UNKNOWN: [&str; 6] = ["auth", "oauth", "tls", "cert", "clientCert", "$include"];

/// Addresses and arguments are stored as they are, so only those pass that can hold no key: an
/// address without a user, a query or a fragment, or a bare program with plain arguments.
fn is_plain(entry: &Value) -> bool {
    let are_named = |key: &str| match entry.at(key) {
        Value::Undefined => true,
        Value::Object(fields) => fields.keys().all(is_variable),
        _ => false,
    };
    if !are_named("headers") || !are_named("env") {
        return false;
    }
    if let Some(address) = entry.at("url").as_str().filter(|url| !url.is_empty()) {
        let is_web =
            |url: Url| matches!(url.scheme(), "http" | "https") && url.username().is_empty();
        return !address.contains(['?', '#', '@']) && Url::parse(address).is_ok_and(is_web);
    }
    let is_program = |name: &str| {
        name.starts_with(|letter: char| letter.is_ascii_alphanumeric()) && is_name(name)
    };
    entry.at("command").as_str().is_some_and(is_program)
        && match entry.at("args") {
            Value::Undefined => true,
            Value::Array(args) => args
                .iter()
                .all(|arg| arg.as_str().is_some_and(is_plain_argument)),
            _ => false,
        }
}

fn is_variable(name: &str) -> bool {
    let is_letter = |letter: char| letter.is_ascii_alphabetic() || letter == '_';
    name.starts_with(is_letter) && name.chars().all(|letter| is_word(letter) || letter == '-')
}

/// Letters, digits, `_`, `.` and `-`.
fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|letter| is_word(letter) || matches!(letter, '.' | '-'))
}

fn is_plain_argument(argument: &str) -> bool {
    static KEY: Pattern = Pattern::new(
        "(?:key|token|secret|pass|auth|header|credential|bearer|cookie|sig)",
        "i",
    );
    let flag = argument
        .strip_prefix("--")
        .or_else(|| argument.strip_prefix('-'));
    let is_flag = flag.is_some_and(|flag| {
        flag.starts_with(|letter: char| letter.is_ascii_alphabetic())
            && flag
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    });
    if is_flag {
        return !KEY.is_in(argument);
    }
    is_package(argument) || is_path(argument)
}

/// A package's name, with its scope and version if it has them.
fn is_package(argument: &str) -> bool {
    let is_start = |name: &str| {
        name.starts_with(|letter: char| letter.is_ascii_alphanumeric()) && is_name(name)
    };
    let name = match argument.strip_prefix('@') {
        Some(scoped) => match scoped.split_once('/') {
            Some((scope, name)) if is_start(scope) => name,
            _ => return false,
        },
        None => argument,
    };
    let (name, version) = match name.split_once('@') {
        Some((name, version)) => (name, Some(version)),
        None => (name, None),
    };
    let is_version = |version: &str| {
        let is_known =
            |letter: char| is_word(letter) || matches!(letter, '.' | '^' | '~' | '*' | '-');
        !version.is_empty() && version.chars().all(is_known)
    };
    is_start(name) && version.is_none_or(is_version)
}

fn is_path(argument: &str) -> bool {
    let path = argument.strip_prefix('~').unwrap_or(argument);
    let path = path.strip_prefix('/').unwrap_or(path);
    let path = path.strip_suffix('/').unwrap_or(path);
    path.split('/').all(is_name)
}

/// A path on the machine the server was set up on.
fn is_local(argument: &str) -> bool {
    let mut letters = argument.chars();
    let has_drive = letters
        .next()
        .is_some_and(|letter| letter.is_ascii_alphabetic())
        && letters.next() == Some(':')
        && matches!(letters.next(), Some('/' | '\\'));
    argument.starts_with('/') || argument.starts_with("~/") || has_drive
}

fn slug(name: &str) -> String {
    static OTHER: Pattern = Pattern::new("[^a-z0-9_-]+", "");
    let slug = OTHER.replaced(&name.to_lowercase(), None, "-");
    let ends = ['-', '_'];
    let slug = js::prefix(slug.trim_start_matches(ends), 64).trim_end_matches(ends);
    if slug.is_empty() { "mcp" } else { slug }.into()
}

impl Server {
    /// None where the settings cannot be taken over.
    pub(crate) fn read(
        contract: &Contract,
        id: String,
        name: &str,
        entry: &Value,
        may_run: &dyn Fn(&str) -> bool,
    ) -> Option<Self> {
        let is_known = UNKNOWN.iter().all(|key| entry.at(key).is_undefined());
        if entry.as_object().is_none() || !is_plain(entry) || !is_known {
            return None;
        }
        let filter = ["toolFilter", "tools"].map(|key| entry.at(key));
        let filter = filter
            .into_iter()
            .find(|filter| filter.as_object().is_some());
        let filter = filter.unwrap_or(&Value::Undefined);
        let names_tools = |key: &str| {
            items(filter, key)
                .iter()
                .any(|tool| tool.as_str().is_some())
        };
        // Only allowed tools can be listed here: without its exclusions it would get more tools.
        if names_tools("exclude") {
            return None;
        }
        let mut warnings = Vec::new();
        // An approved server gets all of its tools.
        if names_tools("include") {
            warnings.push(Warning::DroppedSettings);
        }
        let is_enabled = *entry.at("enabled") != Value::Bool(false);
        let mut config = Object::from_iter([
            ("slug", Value::from(slug(name))),
            ("name", js::prefix(name, 120).into()),
            ("description", "".into()),
            ("enabled", is_enabled.into()),
        ]);
        let named = |key: &str| -> Vec<String> {
            let fields = entry.at(key).as_object();
            fields
                .into_iter()
                .flat_map(|fields| fields.keys().map(ToOwned::to_owned))
                .collect()
        };
        let address = text(entry.at("url"));
        let mut needs = Vec::new();
        let (first, names) = if address.is_empty() {
            let command = text(entry.at("command"));
            let args: Vec<&str> = items(entry, "args")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            if !may_run(command) {
                warnings.insert(0, Warning::UnsupportedCommand);
            }
            // The folder it runs in is dropped, and such paths do not exist on a bot's computer.
            let folder = entry.at("cwd");
            let has_folder = !folder.is_undefined() && folder.as_str() != Some("");
            if has_folder || is_local(command) || args.iter().any(|arg| is_local(arg)) {
                warnings.push(Warning::LocalPath);
            }
            config.insert("transport", "stdio");
            config.insert("command", command);
            config.insert(
                "args",
                args.iter().map(|arg| (*arg).into()).collect::<Vec<Value>>(),
            );
            config.insert("env", Object::new());
            needs.push(Need::Program(command.into()));
            let env = named("env");
            if !env.is_empty() {
                needs.push(Need::Env(env.clone()));
            }
            let line = std::iter::once(command)
                .chain(args)
                .collect::<Vec<_>>()
                .join(" ");
            (line, env)
        } else {
            let kind = format!("{}{}", text(entry.at("transport")), text(entry.at("type")));
            let has_events = kind.to_lowercase().contains("sse");
            config.insert(
                "transport",
                if has_events { "sse" } else { "streamable_http" },
            );
            config.insert("endpoint", address);
            config.insert("headers", Object::new());
            let headers = named("headers");
            if !headers.is_empty() {
                needs.push(Need::Credentials(headers.clone()));
            }
            (address.to_owned(), headers)
        };
        if warnings.contains(&Warning::LocalPath) {
            needs.push(Need::LocalPaths);
        }
        let status = if warnings.contains(&Warning::UnsupportedCommand) {
            Status::Unsupported("unsupported_command")
        } else {
            Status::of(needs)
        };
        let content = std::iter::once(first)
            .chain(names)
            .collect::<Vec<_>>()
            .join("\n");
        Some(Self {
            id,
            title: name.into(),
            content,
            config: contract.shape("mcp/config", &config.into()).ok()?,
            warnings,
            status,
        })
    }
}
