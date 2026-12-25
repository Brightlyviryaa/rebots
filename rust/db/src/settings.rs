//! Where the database is and how to reach it: what the `pg` and `pg-connection-string` packages
//! read from a connection string and the `PG*` variables.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use tokio_postgres::Config;
use tokio_postgres::config::{SslMode, SslNegotiation};
use url::Url;

use crate::scope::BypassKey;

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// What `encodeURI` leaves as it is.
const URI: AsciiSet = NON_ALPHANUMERIC
    .remove(b';')
    .remove(b',')
    .remove(b'/')
    .remove(b'?')
    .remove(b':')
    .remove(b'@')
    .remove(b'&')
    .remove(b'=')
    .remove(b'+')
    .remove(b'$')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'#');
const DUMMY_HOST: &str = "___DUMMY___";
const SSL_FILES: [&str; 3] = ["sslcert", "sslkey", "sslrootcert"];

/// How the server's certificate is checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verify {
    /// It has to be trusted and to name the host.
    Full,
    /// It has to be trusted.
    Trusted,
    /// Any certificate will do. Only when the operator asks for it.
    Nothing,
}

/// The files name certificates and keys in PEM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tls {
    pub verify: Verify,
    pub roots: Option<String>,
    pub certificate: Option<String>,
    pub key: Option<String>,
    pub direct: bool,
}

#[derive(Clone)]
pub struct Settings {
    pub config: Config,
    pub tls: Option<Tls>,
    /// Made from the password, so it is as secret.
    pub bypass: BypassKey,
}

impl fmt::Debug for Settings {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Settings")
    }
}

/// Whether a `%` in the text does not start an escape, which means the text was not encoded.
fn has_stray_percent(text: &str) -> bool {
    let bytes = text.as_bytes();
    let hex = |at: usize| bytes.get(at).map(u8::is_ascii_hexdigit);
    bytes.iter().enumerate().any(|(at, byte)| {
        *byte == b'%'
            && match hex(at + 1) {
                Some(true) => hex(at + 2) == Some(false),
                other => other == Some(false),
            }
    })
}

/// Encodes what was written unencoded, keeping the escapes made of digits.
fn normalized(text: &str) -> Cow<'_, str> {
    if !text.contains(' ') && !has_stray_percent(text) {
        return Cow::Borrowed(text);
    }
    let encoded = utf8_percent_encode(text, &URI).to_string();
    let mut kept = String::with_capacity(encoded.len());
    let mut rest = encoded.as_str();
    while let Some(at) = rest.find("%25") {
        let after = rest.get(at + 3..).unwrap_or_default();
        let digits = after
            .get(..2)
            .is_some_and(|next| next.bytes().all(|byte| byte.is_ascii_digit()));
        kept.push_str(rest.get(..at).unwrap_or_default());
        kept.push_str(if digits { "%" } else { "%25" });
        rest = after;
    }
    kept.push_str(rest);
    Cow::Owned(kept)
}

/// The refusal never repeats the connection string: it holds the password.
const UNREADABLE: &str = "DATABASE_URL is not a valid connection string";

fn decoded(text: &str) -> Result<String, String> {
    percent_decode_str(text)
        .decode_utf8()
        .map(Cow::into_owned)
        .map_err(|_| UNREADABLE.to_owned())
}

fn parsed(text: &str) -> Result<(Url, bool), String> {
    if let Ok(url) = Url::parse(text) {
        return Ok((url, false));
    }
    let named = text.replacen("@/", &format!("@{DUMMY_HOST}/"), 1);
    let url = Url::parse(&named).map_err(|_| UNREADABLE.to_owned())?;
    Ok((url, true))
}

struct Parts {
    /// Whether it has the form `postgres://user:password@/database`.
    unnamed_host: bool,
    query: HashMap<String, String>,
    user: String,
    password: String,
    host: String,
    port: String,
    database: Option<String>,
}

fn parts(connection_string: &str) -> Result<Parts, String> {
    let text = normalized(connection_string);
    let (url, unnamed_host) = parsed(&text)?;
    if !matches!(url.scheme(), "postgres" | "postgresql") {
        return Err(UNREADABLE.into());
    }
    let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
    let given = |name: &str| query.get(name).filter(|value| !value.is_empty()).cloned();
    let named = if unnamed_host {
        ""
    } else {
        url.host_str().unwrap_or_default()
    };
    let named = named
        .strip_prefix('[')
        .and_then(|inner| inner.strip_suffix(']'))
        .unwrap_or(named);
    let path = url.path().strip_prefix('/').unwrap_or_default();
    Ok(Parts {
        unnamed_host,
        user: match given("user") {
            Some(user) => user,
            None => decoded(url.username())?,
        },
        password: match given("password") {
            Some(password) => password,
            None => decoded(url.password().unwrap_or_default())?,
        },
        host: match given("host") {
            Some(host) => host,
            None => decoded(named)?,
        },
        port: given("port")
            .or_else(|| url.port().map(|port| port.to_string()))
            .unwrap_or_default(),
        database: Some(decoded(path)?).filter(|name| !name.is_empty()),
        query,
    })
}

fn tls(query: &HashMap<String, String>, env: Env) -> Result<Option<Tls>, String> {
    let given = |name: &str| query.get(name).filter(|value| !value.is_empty());
    let file = |name: &str| {
        given(name)
            .map(|path| {
                std::fs::read_to_string(path)
                    .map_err(|error| format!("{name} is unreadable: {error}"))
            })
            .transpose()
    };
    let negotiation = given("sslnegotiation")
        .cloned()
        .or_else(|| env("PGSSLNEGOTIATION").filter(|value| !value.is_empty()));
    let direct = match negotiation.as_deref() {
        None | Some("postgres") => false,
        Some("direct") => true,
        Some(other) => {
            return Err(format!(
                "Invalid sslnegotiation value: \"{other}\". Valid values are \"postgres\" and \"direct\"."
            ));
        }
    };
    let mode = given("sslmode").map(String::as_str);
    let mut tls = Tls {
        verify: Verify::Full,
        roots: file("sslrootcert")?,
        certificate: file("sslcert")?,
        key: file("sslkey")?,
        direct,
    };
    let written = mode.is_some() || SSL_FILES.iter().any(|name| given(name).is_some());
    let wanted = if written {
        let libpq = given("uselibpqcompat").is_some_and(|value| value == "true");
        match mode {
            Some("disable") => false,
            Some("no-verify") if !libpq => {
                tls.verify = Verify::Nothing;
                true
            }
            Some("prefer") if libpq => {
                tls.verify = Verify::Nothing;
                true
            }
            Some("require") if libpq => {
                tls.verify = if tls.roots.is_some() {
                    Verify::Trusted
                } else {
                    Verify::Nothing
                };
                true
            }
            Some("verify-ca") if libpq => {
                if tls.roots.is_none() {
                    return Err("sslmode=verify-ca needs sslrootcert, because anyone can get a certificate from a public authority. Name one, or use sslmode=verify-full.".into());
                }
                tls.verify = Verify::Trusted;
                true
            }
            _ => true,
        }
    } else {
        match given("ssl").map(String::as_str) {
            Some("0") => false,
            Some("no-verify") => {
                tls.verify = Verify::Nothing;
                true
            }
            Some(_) => true,
            None if direct && given("sslnegotiation").is_some() => true,
            None => match env("PGSSLMODE").as_deref() {
                Some("prefer" | "require" | "verify-ca" | "verify-full") => true,
                Some("no-verify") => {
                    tls.verify = Verify::Nothing;
                    true
                }
                _ => false,
            },
        }
    };
    if direct && !wanted {
        return Err("sslnegotiation=direct requires SSL to be enabled".into());
    }
    Ok(wanted.then_some(tls))
}

/// The server settings a connection string can carry, as `-c name=value` options.
const SESSION: [&str; 3] = [
    "statement_timeout",
    "lock_timeout",
    "idle_in_transaction_session_timeout",
];

fn session_options(query: &HashMap<String, String>, env: Env) -> Option<String> {
    let given = |name: &str| query.get(name).filter(|value| !value.is_empty()).cloned();
    let mut options: Vec<String> = given("options")
        .or_else(|| env("PGOPTIONS").filter(|value| !value.is_empty()))
        .into_iter()
        .collect();
    for name in SESSION {
        // `pg` reads these as whole numbers, so nothing else reaches the server's command line.
        let digits = given(name).and_then(|value| value.parse::<u32>().ok());
        if let Some(value) = digits.filter(|value| *value > 0) {
            options.push(format!("-c {name}={value}"));
        }
    }
    (!options.is_empty()).then(|| options.join(" "))
}

impl Settings {
    /// Reads a connection string, with the `PG*` variables filling in what it leaves out.
    pub fn parse(connection_string: &str, env: Env) -> Result<Self, String> {
        let parts = parts(connection_string)?;
        // As the migration step derives it: from the connection string alone, and not from one
        // without a host, which it cannot read.
        let bypass = BypassKey::from_password(if parts.unnamed_host {
            ""
        } else {
            &parts.password
        });
        let or_env = |value: String, name: &str| {
            Some(value)
                .filter(|value| !value.is_empty())
                .or_else(|| env(name).filter(|value| !value.is_empty()))
        };
        let user = or_env(parts.user, "PGUSER")
            .or_else(|| env("USER"))
            .ok_or("DATABASE_URL names no user")?;
        let port = or_env(parts.port, "PGPORT").unwrap_or_else(|| "5432".into());
        let port = port
            .parse()
            .map_err(|_| "DATABASE_URL has an invalid port".to_owned())?;
        let database = or_env(parts.database.unwrap_or_default(), "PGDATABASE");
        let tls = tls(&parts.query, env)?;
        let mut config = Config::new();
        config
            .host(or_env(parts.host, "PGHOST").unwrap_or_else(|| "localhost".into()))
            .port(port)
            .dbname(database.unwrap_or_else(|| user.clone()))
            .user(user)
            .ssl_mode(if tls.is_some() {
                SslMode::Require
            } else {
                SslMode::Disable
            });
        if let Some(password) = or_env(parts.password, "PGPASSWORD") {
            config.password(password);
        }
        if tls.as_ref().is_some_and(|tls| tls.direct) {
            config.ssl_negotiation(SslNegotiation::Direct);
        }
        if let Some(options) = session_options(&parts.query, env) {
            config.options(options);
        }
        let name = parts.query.get("application_name").cloned();
        if let Some(name) = or_env(name.unwrap_or_default(), "PGAPPNAME") {
            config.application_name(name);
        }
        Ok(Self {
            config,
            tls,
            bypass,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio_postgres::config::Host;

    fn none(_: &str) -> Option<String> {
        None
    }

    fn read(text: &str) -> Settings {
        Settings::parse(text, &none).unwrap()
    }

    #[test]
    fn reads_what_pg_reads() {
        let plain = read("postgres://app:p%40ss@db.internal:6543/rakazo?schema=public");
        assert_eq!(plain.config.get_user(), Some("app"));
        assert_eq!(plain.config.get_password(), Some(&b"p@ss"[..]));
        assert_eq!(plain.config.get_dbname(), Some("rakazo"));
        assert_eq!(plain.config.get_ports(), [6543]);
        assert_eq!(plain.tls, None);
        // A password written without encoding.
        let raw = read("postgresql://app:50%off now@db/rakazo");
        assert_eq!(raw.config.get_password(), Some(&b"50%off now"[..]));
        let socket = read("postgres://app:x@/rakazo?host=/var/run/postgresql");
        assert!(matches!(&socket.config.get_hosts()[0], Host::Unix(_)));
        assert_eq!(socket.config.get_dbname(), Some("rakazo"));
    }

    #[test]
    fn checks_certificates_unless_told_otherwise() {
        let verify = |query: &str| {
            let settings = read(&format!("postgres://a:b@db/c?{query}"));
            settings.tls.map(|tls| tls.verify)
        };
        assert_eq!(verify("sslmode=require"), Some(Verify::Full));
        assert_eq!(verify("ssl=true"), Some(Verify::Full));
        assert_eq!(verify("sslmode=no-verify"), Some(Verify::Nothing));
        assert_eq!(
            verify("sslmode=require&uselibpqcompat=true"),
            Some(Verify::Nothing)
        );
        assert_eq!(verify("sslmode=disable"), None);
        assert_eq!(verify(""), None);
    }

    #[test]
    fn refusals_do_not_repeat_the_password() {
        for text in [
            "postgres://a:hunter2@[bad/c",
            "hunter2",
            "mysql://a:hunter2@h/c",
        ] {
            let refusal = Settings::parse(text, &none).unwrap_err();
            assert!(!refusal.contains("hunter2"), "{refusal}");
        }
    }
}
