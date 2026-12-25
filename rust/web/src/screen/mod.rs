//! The `/novnc` proxy to bots' computer screens. Mirrors `apps/web/server/screen-proxy.ts` and
//! `attachNovncProxy`.
//!
//! The computer behind a screen is untrusted: it gets only the headers noVNC needs, its pages are
//! sandboxed, and an open screen is rechecked with the API every second.

mod authority;
mod http;
mod page;
mod socket;
mod target;
mod watch;

pub use authority::Authority;
pub use http::serve;
pub use page::Rewriter;
pub use socket::upgrade;

use ::http::StatusCode;
use serde_json::Value;

use rakazo_core::logging::Bindings;

/// Why a screen request was not let through.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    InvalidPath,
    Rejected,
    InvalidResponse,
    /// The authority did not answer, so it has not judged the capability.
    Unavailable,
}

impl Refusal {
    fn reason(self) -> &'static str {
        match self {
            Self::InvalidPath => "invalid_path",
            Self::Rejected => "authority_rejected",
            Self::InvalidResponse => "invalid_authority_response",
            Self::Unavailable => "authority_unavailable",
        }
    }

    fn answer(self) -> (StatusCode, &'static str) {
        match self {
            Self::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "Screen unavailable"),
            _ => (
                StatusCode::FORBIDDEN,
                "Invalid or expired screen capability",
            ),
        }
    }
}

/// The screen path a URL names. Stock noVNC joins host, "/" and an absolute path, so its socket
/// arrives as `//novnc/...`.
pub fn request_path(url: &str) -> Option<String> {
    let path = if url.starts_with("//") {
        format!("/{}", url.trim_start_matches('/'))
    } else {
        url.to_owned()
    };
    path.starts_with("/novnc/").then_some(path)
}

/// For a status-only probe, the screen URL it asks about, exactly as the screen page sends it.
fn probe_path(url: &str) -> Option<String> {
    const MARK: &str = "rakazo_probe=1";
    let (path, query) = url.split_once('?')?;
    if !query.split('&').any(|pair| pair == MARK) {
        return None;
    }
    let rest: Vec<&str> = query.split('&').filter(|pair| *pair != MARK).collect();
    Some(if rest.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{}", rest.join("&"))
    })
}

/// When the capability in a path runs out, in milliseconds since 1970.
fn capability_expiry(path: &str) -> Option<u64> {
    const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
    let sealed = path
        .strip_prefix("/novnc/session/view/")
        .or_else(|| path.strip_prefix("/novnc/session/control/"))?;
    let (expiry, _) = sealed.split_once('.')?;
    if !expiry.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    expiry
        .parse()
        .ok()
        .filter(|expiry| *expiry <= MAX_SAFE_INTEGER)
}

fn bindings(path: &str) -> Bindings {
    let policy = if path.starts_with("/novnc/session/control/") {
        "control"
    } else {
        "view"
    };
    vec![
        (
            "screen.connection_id",
            uuid::Uuid::new_v4().to_string().into(),
        ),
        ("screen.policy", policy.into()),
    ]
}

fn with(bindings: &Bindings, more: impl IntoIterator<Item = (&'static str, Value)>) -> Bindings {
    bindings.iter().cloned().chain(more).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_a_screen_url_says() {
        assert_eq!(request_path("//novnc/a").as_deref(), Some("/novnc/a"));
        assert_eq!(request_path("/rpc/x"), None);
        let page = "/novnc/session/view/1.x/vnc.html";
        assert_eq!(
            probe_path(&format!("{page}?a=1&rakazo_probe=1&b")),
            Some(format!("{page}?a=1&b"))
        );
        assert_eq!(
            probe_path(&format!("{page}?rakazo_probe=1")).as_deref(),
            Some(page)
        );
        assert_eq!(probe_path(&format!("{page}?rakazo_probe=12")), None);
        assert_eq!(
            capability_expiry("/novnc/session/control/123.tok/x"),
            Some(123)
        );
        for bad in [
            "/novnc/session/view/.x",
            "/novnc/session/view/9007199254740992.x",
            "/novnc/session/other/1.x",
        ] {
            assert_eq!(capability_expiry(bad), None, "{bad}");
        }
    }
}
