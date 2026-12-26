//! What goes wrong with a tool server, in the words that people and logs already know. Those of
//! network failures are Node's.

use std::error::Error;
use std::io;
use std::sync::LazyLock;

use crate::oauth::CREDENTIAL;
use rakazo_core::egress::{Refused, TooSlow, Unreached};
use rakazo_core::failure::{Failure, Kind};
use rakazo_core::fetch::{LATE, REFUSED};
use rakazo_core::js;
use rakazo_core::logging::{UNKNOWN, error_code};
use rakazo_core::messages::redaction::redact;
use regex::Regex;
use rustls::CertificateError;
use rustls::pki_types::ServerName;

/// The names that failures are told apart by.
pub const SETUP: &str = "ConnectionSetupError";
pub const REDIRECT: &str = "ConnectorRedirectError";
/// The request may have reached the server.
pub const SENT: &str = "RemoteRequestSentError";
pub const TOO_LARGE: &str = "McpResponseTooLargeError";
/// An answer over Streamable HTTP that is none, with its status where it has one of its own.
pub const HTTP: &str = "StreamableHTTPError";
pub const SSE: &str = "SseError";
/// The server's own error, or that no answer came. Its code is a number.
pub const PROTOCOL: &str = "McpError";
/// The server wants a sign-in.
pub const UNAUTHORIZED: &str = "UnauthorizedError";
/// What JavaScript calls most failures of a request.
pub const TYPE: &str = "TypeError";

/// Something the person who set up the connection can put right.
pub fn setup(message: impl Into<String>) -> Failure {
    Failure::named(SETUP, message)
}

/// A host that must not be asked. It is the failure's code.
pub fn refused(host: &str, reason: &str) -> Failure {
    Failure::named(REFUSED, reason).with_code(host)
}

pub fn redirect(message: impl Into<String>) -> Failure {
    Failure::named(REDIRECT, message)
}

pub fn too_large(most: usize) -> Failure {
    let most = most.div_ceil(1024 * 1024);
    let message = format!("MCP server response exceeds {most} MB");
    Failure::named(TOO_LARGE, message)
}

pub fn unauthorized() -> Failure {
    Failure::named(UNAUTHORIZED, "Unauthorized")
}

pub fn http(status: u16, message: impl AsRef<str>) -> Failure {
    not_http(message).with_status(status)
}

/// An answer that is no part of the protocol, though its status was a good one.
pub fn not_http(message: impl AsRef<str>) -> Failure {
    let message = format!("Streamable HTTP error: {}", message.as_ref());
    Failure::named(HTTP, message)
}

pub fn protocol(code: i64, message: impl AsRef<str>) -> Failure {
    let message = format!("MCP error {code}: {}", message.as_ref());
    Failure::named(PROTOCOL, message).with_code(code.to_string())
}

/// The connection ended before the answer came.
pub fn closed() -> Failure {
    protocol(-32000, "Connection closed")
}

/// The name JavaScript gives an error. Some kinds have none of their own there.
pub fn name(failure: &Failure) -> &'static str {
    match failure.kind {
        Kind::Named(REFUSED) => SETUP,
        Kind::Named(HTTP | SSE | UNAUTHORIZED | CREDENTIAL) => "Error",
        Kind::Named(name) => name,
        _ => failure.name(),
    }
}

/// How far to look for what caused a failure.
const DEEPEST: usize = 5;

/// Codes of a host that could not be reached, or that broke the connection.
const UNREACHABLE: [&str; 24] = [
    "ENOTFOUND",
    "EAI_AGAIN",
    "EAI_FAIL",
    "ENODATA",
    "ECONNREFUSED",
    "ECONNRESET",
    "ETIMEDOUT",
    "EHOSTUNREACH",
    "ENETUNREACH",
    "EPIPE",
    "UND_ERR_SOCKET",
    "UND_ERR_CONNECT_TIMEOUT",
    "UND_ERR_HEADERS_TIMEOUT",
    "UND_ERR_BODY_TIMEOUT",
    "CERT_HAS_EXPIRED",
    "CERT_NOT_YET_VALID",
    "CERT_REVOKED",
    "CERT_UNTRUSTED",
    "CERT_SIGNATURE_FAILURE",
    "DEPTH_ZERO_SELF_SIGNED_CERT",
    "SELF_SIGNED_CERT_IN_CHAIN",
    "UNABLE_TO_GET_ISSUER_CERT",
    "UNABLE_TO_GET_ISSUER_CERT_LOCALLY",
    "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
];

/// A failure and those that caused it.
pub fn causes(failure: &Failure) -> impl Iterator<Item = &Failure> {
    let all = std::iter::successors(Some(failure), |failure| failure.cause.as_deref());
    all.take(DEEPEST + 1)
}

/// Whether the host gave no answer, which another time it may.
pub fn is_unreachable(failure: &Failure) -> bool {
    causes(failure).any(|failure| {
        let code = failure.code.as_deref().unwrap_or_default();
        let is_name = code == "ERR_TLS_CERT_ALTNAME_INVALID";
        failure.is(SENT) || failure.is(LATE) || is_name || UNREACHABLE.contains(&code)
    })
}

/// What a failure says, or else what caused it, so that nobody reads an empty text.
pub fn said(failure: &Failure) -> String {
    let spoken = causes(failure).take(4).find(|it| !it.message.is_empty());
    if let Some(failure) = spoken {
        return failure.message.clone();
    }
    let last = causes(failure).take(4).last().unwrap_or(failure);
    match &last.code {
        Some(code) => format!("{} {code}", name(last)),
        None => format!("{} without a message", name(last)),
    }
}

/// The code of a [`PROTOCOL`] failure.
pub fn protocol_code(failure: &Failure) -> Option<i64> {
    let code = failure.is(PROTOCOL).then_some(failure.code.as_deref()?)?;
    code.parse().ok()
}

/// A name that has no address, as Node says it.
pub fn lookup_failed(host: &str, error: &io::Error) -> Failure {
    // Only the system's own words tell why.
    let said = error.to_string();
    let code = if ["emporary failure", "ry again"]
        .iter()
        .any(|it| said.contains(it))
    {
        "EAI_AGAIN"
    } else if said.contains("on-recoverable failure") {
        "EAI_FAIL"
    } else {
        "ENOTFOUND"
    };
    Failure::new(format!("getaddrinfo {code} {host}")).with_code(code)
}

/// What a certificate's check says, and Node's code for it.
fn certificate(error: &CertificateError) -> (String, &'static str) {
    use CertificateError::*;
    let (message, code) = match error {
        Expired | ExpiredContext { .. } => ("certificate has expired", "CERT_HAS_EXPIRED"),
        NotValidYet | NotValidYetContext { .. } => {
            ("certificate is not yet valid", "CERT_NOT_YET_VALID")
        }
        Revoked => ("certificate revoked", "CERT_REVOKED"),
        BadSignature => ("certificate signature failure", "CERT_SIGNATURE_FAILURE"),
        UnknownIssuer => (
            "unable to verify the first certificate",
            "UNABLE_TO_VERIFY_LEAF_SIGNATURE",
        ),
        NotValidForName => (
            "Hostname/IP does not match certificate's altnames",
            "ERR_TLS_CERT_ALTNAME_INVALID",
        ),
        NotValidForNameContext {
            expected,
            presented,
        } => {
            let host = expected.to_str();
            let within = |kind: &str| {
                let kind = format!("{kind}(");
                let names = presented.iter();
                let names = names.filter_map(move |name| name.strip_prefix(&kind));
                names.map(|name| name.trim_end_matches(')').trim_matches('"').to_owned())
            };
            let addresses: Vec<String> = within("IpAddress").collect();
            let reason = if matches!(expected, ServerName::IpAddress(_)) {
                format!(
                    "IP: {host} is not in the cert's list: {}",
                    addresses.join(", ")
                )
            } else {
                let addresses = addresses.iter().map(|it| format!("IP Address:{it}"));
                let names = within("DnsName").map(|name| format!("DNS:{name}"));
                let names: Vec<String> = names.chain(addresses).collect();
                let names = names.join(", ");
                format!("Host: {host}. is not in the cert's altnames: {names}")
            };
            let message = format!("Hostname/IP does not match certificate's altnames: {reason}");
            return (message, "ERR_TLS_CERT_ALTNAME_INVALID");
        }
        other => {
            let message = format!("certificate not trusted: {other:?}");
            return (message, "CERT_UNTRUSTED");
        }
    };
    (message.into(), code)
}

pub fn of_type(message: impl Into<String>) -> Failure {
    Failure::named(TYPE, message)
}

pub fn wrong_address() -> Failure {
    of_type("Invalid URL").with_code("ERR_INVALID_URL")
}

/// Why a request got no answer, and whether it may have been sent.
pub struct Unanswered {
    pub detail: String,
    pub code: Option<&'static str>,
    pub sent: bool,
    /// The host must not be asked, by a check made as the connection was opened.
    pub refused: Option<Box<Failure>>,
}

impl Unanswered {
    fn new(detail: impl Into<String>, code: &'static str, sent: bool) -> Self {
        Self {
            detail: detail.into(),
            code: Some(code),
            sent,
            refused: None,
        }
    }

    /// The failure as `fetch` tells it, with the reason and its code behind it.
    pub fn failure(&self) -> Failure {
        let cause = match &self.refused {
            Some(refused) => (**refused).clone(),
            None => Failure::new(self.detail.clone()),
        };
        of_type("fetch failed").caused_by(match self.code {
            Some(code) => cause.with_code(code),
            None => cause,
        })
    }

    pub fn too_slow() -> Self {
        Self::new("Headers Timeout Error", "UND_ERR_HEADERS_TIMEOUT", true)
    }

    /// Reads an error of the HTTP client.
    pub fn of(host: &str, error: &hyper_util::client::legacy::Error) -> Self {
        let mut next: Option<&(dyn Error + 'static)> = Some(error);
        let mut last = error.to_string();
        while let Some(error) = next {
            if let Some(refusal) = error.downcast_ref::<Refused>() {
                return Self {
                    detail: refusal.reason.into(),
                    code: None,
                    sent: true,
                    refused: Some(Box::new(refused(&refusal.host, refusal.reason))),
                };
            }
            if let Some(late) = error.downcast_ref::<TooSlow>() {
                return Self::new(late.to_string(), "UND_ERR_CONNECT_TIMEOUT", false);
            }
            if let Some(unreached) = error.downcast_ref::<Unreached>() {
                return Self::new(unreached.to_string(), error_code(unreached), false);
            }
            if let Some(tls) = error.downcast_ref::<rustls::Error>() {
                return match tls {
                    rustls::Error::InvalidCertificate(error) => {
                        let (detail, code) = certificate(error);
                        Self::new(detail, code, false)
                    }
                    other => Self::new(other.to_string(), "EPROTO", true),
                };
            }
            last = error.to_string();
            next = behind(error);
        }
        if error.is_connect() {
            if last.contains("failed to lookup address") {
                let failure = lookup_failed(host, &io::Error::other(last));
                return Self {
                    code: Some(match failure.code.as_deref() {
                        Some("EAI_AGAIN") => "EAI_AGAIN",
                        Some("EAI_FAIL") => "EAI_FAIL",
                        _ => "ENOTFOUND",
                    }),
                    detail: failure.message,
                    sent: false,
                    refused: None,
                };
            }
            if last.contains("tls handshake eof") {
                let text = "Client network socket disconnected before secure TLS connection was established";
                return Self::new(text, "ECONNRESET", true);
            }
        }
        let (detail, code) = broken(error, last);
        Self {
            detail,
            code,
            sent: true,
            refused: None,
        }
    }
}

/// What an error comes from. One of a connection does not name the error it was made of.
fn behind<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a (dyn Error + 'static)> {
    let of_socket = error.downcast_ref::<io::Error>();
    match of_socket.and_then(io::Error::get_ref) {
        Some(inner) => Some(inner),
        None => error.source(),
    }
}

/// How an open connection broke.
fn broken(error: &(dyn Error + 'static), last: String) -> (String, Option<&'static str>) {
    let mut next = Some(error);
    while let Some(error) = next {
        let of_http = error.downcast_ref::<hyper::Error>();
        let of_socket = error.downcast_ref::<io::Error>();
        if of_http.is_some_and(|it| it.is_incomplete_message() || it.is_closed())
            || of_socket.is_some_and(|it| it.kind() == io::ErrorKind::UnexpectedEof)
        {
            return ("other side closed".into(), Some("UND_ERR_SOCKET"));
        }
        next = behind(error);
    }
    match error_code(error) {
        UNKNOWN => (last, None),
        code @ "EPIPE" => (format!("write {code}"), Some(code)),
        code => (format!("read {code}"), Some(code)),
    }
}

/// An answer whose body did not arrive whole.
pub fn cut_off(error: &(dyn Error + 'static)) -> Failure {
    let mut last = error.to_string();
    let mut next = behind(error);
    while let Some(error) = next {
        last = error.to_string();
        next = behind(error);
    }
    let (detail, code) = broken(error, last);
    let cause = Failure::new(detail).with_code(code.unwrap_or("UND_ERR_SOCKET"));
    terminated(cause)
}

/// An answer that ended before its time.
pub fn terminated(cause: Failure) -> Failure {
    of_type(format!("terminated ({cause})")).caused_by(cause)
}

/// A message without credentials, short enough to be kept.
pub fn sanitize(message: &str, secrets: &[String]) -> String {
    let hidden = AFTER_BEARER.as_ref().map(|bearer| {
        let text = bearer.replace_all(message, "Bearer [redacted]");
        TRIGGER_KEY
            .as_ref()
            .map(|key| key.replace_all(&text, "[redacted]").into_owned())
    });
    match hidden {
        Ok(Ok(text)) => js::prefix(&redact(&text, secrets), 2_000).to_owned(),
        _ => "[redacted]".into(),
    }
}

static AFTER_BEARER: Pattern = LazyLock::new(|| {
    let space = r"[\s\u{feff}&&[^\u{85}]]";
    let other = r"[^\s\u{feff}]|\u{85}";
    Regex::new(&format!("(?i-u:bearer){space}+(?:{other})+"))
});
static TRIGGER_KEY: Pattern = LazyLock::new(|| Regex::new("trg_(?:live|test)_[A-Za-z0-9_-]+"));
type Pattern = LazyLock<Result<Regex, regex::Error>>;
