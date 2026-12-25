//! Makes noVNC's pages work in the sandbox the proxy puts them in. Mirrors
//! `apps/web/server/novnc-html.ts`; the injected markup is generated from it.

use http::header::{self, HeaderMap, HeaderValue};
use regex::Regex;

use rakazo_core::headers::joined;

pub const MAX_HTML_BYTES: usize = 1024 * 1024;
const VIEW_SHIM: &str = include_str!("../../generated/novnc-shim.view.html");
const CONTROL_SHIM: &str = include_str!("../../generated/novnc-shim.control.html");
const CLIPBOARD: &str = include_str!("../../generated/novnc-clipboard.html");
const SANDBOX: HeaderValue = HeaderValue::from_static("sandbox allow-scripts allow-pointer-lock");
const HOP_BY_HOP: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Response headers that would act on the app's own origin.
pub fn remove_sensitive(headers: &mut HeaderMap) {
    for name in ["clear-site-data", "set-cookie", "set-cookie2"] {
        headers.remove(name);
    }
}

/// Screens are untrusted even when their link is opened outside the app's frame.
pub fn sandboxed(headers: &HeaderMap) -> HeaderMap {
    let mut safe = headers.clone();
    for name in joined(headers, header::CONNECTION)
        .unwrap_or_default()
        .split(',')
    {
        safe.remove(name.trim());
    }
    for name in HOP_BY_HOP {
        safe.remove(name);
    }
    remove_sensitive(&mut safe);
    // Separate policies intersect: an upstream allow-same-origin cannot relax this sandbox, and
    // the provider's own restrictions stay in force.
    safe.append(header::CONTENT_SECURITY_POLICY, SANDBOX);
    // Module imports from the opaque sandbox origin still need noVNC's files.
    safe.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    // A CDN must pass the screen through untouched: what it injects breaks noVNC's modules.
    let cache = joined(&safe, header::CACHE_CONTROL).filter(|cache| !cache.is_empty());
    let cache = cache.map_or_else(
        || "no-transform".into(),
        |cache| format!("{cache}, no-transform"),
    );
    if let Ok(cache) = HeaderValue::from_str(&cache) {
        safe.insert(header::CACHE_CONTROL, cache);
    }
    safe
}

pub fn is_novnc_page(path: &str) -> bool {
    url::Url::parse("http://upstream.invalid")
        .and_then(|base| base.join(path))
        .is_ok_and(|url| {
            matches!(
                url.path().rsplit('/').next(),
                Some("vnc.html" | "vnc_lite.html" | "embed.html")
            )
        })
}

/// Asks for a noVNC page whole and uncompressed. Without validators the computer cannot answer
/// 304, which would let a browser keep a copy cached before it was rewritten.
pub fn request_whole(headers: &mut HeaderMap) {
    headers.remove(header::IF_MODIFIED_SINCE);
    headers.remove(header::IF_NONE_MATCH);
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
}

/// Only uncompressed HTML for a noVNC page is rewritten.
pub fn should_rewrite(headers: &HeaderMap, path: &str) -> bool {
    let read = |name| {
        joined(headers, name)
            .unwrap_or_default()
            .trim()
            .to_lowercase()
    };
    let encoding = read(header::CONTENT_ENCODING);
    let content_type = read(header::CONTENT_TYPE);
    is_novnc_page(path)
        && (encoding.is_empty() || encoding == "identity")
        && (content_type.contains("text/html") || content_type.contains("application/xhtml+xml"))
}

/// Links are reused while their seal is valid, so a rewritten page is never stored.
pub fn rewritten(headers: &mut HeaderMap) {
    for name in [
        header::CONTENT_LENGTH,
        header::ETAG,
        header::LAST_MODIFIED,
        header::EXPIRES,
    ] {
        headers.remove(name);
    }
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-transform"),
    );
}

pub struct Rewriter {
    stock_page: Regex,
    script: Regex,
}

impl Rewriter {
    pub fn new() -> Result<Self, regex::Error> {
        Ok(Self {
            stock_page: Regex::new(r#"(?i)<script\b[^>]*\bsrc=["'](?:\./)?app/ui\.js["']"#)?,
            script: Regex::new(r"(?i)<script\b")?,
        })
    }

    /// Replaces both storages, keeps browser extensions from taking the page down, and reports the
    /// screen's state to the app.
    pub fn rewrite(&self, html: &str, view_only: bool) -> String {
        let shim = if view_only { VIEW_SHIM } else { CONTROL_SHIM };
        let mut page = html.to_owned();
        if !view_only && self.stock_page.is_match(&page) {
            page = page.replacen("</head>", &format!("{CLIPBOARD}</head>"), 1);
        }
        if page.contains("<head>") {
            return page.replacen("<head>", &format!("<head>{shim}"), 1);
        }
        self.script
            .replacen(&page, 1, regex::NoExpand(&format!("{shim}<script")))
            .into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandboxes_a_response_and_drops_what_acts_on_the_app() {
        let mut upstream = HeaderMap::new();
        for (name, value) in [
            ("content-security-policy", "sandbox allow-same-origin"),
            ("set-cookie", "a=1"),
            ("clear-site-data", "*"),
            ("connection", "x-hop, close"),
            ("x-hop", "1"),
            ("cache-control", "max-age=5"),
            ("content-type", "text/html"),
        ] {
            upstream.append(name, HeaderValue::from_static(value));
        }
        let safe = sandboxed(&upstream);
        for name in ["set-cookie", "clear-site-data", "connection", "x-hop"] {
            assert!(!safe.contains_key(name), "{name}");
        }
        let policies: Vec<_> = safe.get_all("content-security-policy").iter().collect();
        assert_eq!(
            policies,
            [
                "sandbox allow-same-origin",
                "sandbox allow-scripts allow-pointer-lock"
            ]
        );
        assert_eq!(safe["cache-control"], "max-age=5, no-transform");
    }

    #[test]
    fn rewrites_only_what_a_screen_needs() {
        let rewriter = Rewriter::new().unwrap();
        let stock = r#"<html><head><title>x</title><script type="module" src="app/ui.js"></script></head></html>"#;
        let control = rewriter.rewrite(stock, false);
        assert!(control.starts_with(&format!("<html><head>{CONTROL_SHIM}<title>")));
        assert!(control.contains(&format!("{CLIPBOARD}</head>")));
        assert!(!rewriter.rewrite(stock, true).contains(CLIPBOARD));
        assert_eq!(
            rewriter.rewrite("<SCRIPT>1", true),
            format!("{VIEW_SHIM}<script>1")
        );
        assert_eq!(rewriter.rewrite("", true), "");
        assert!(is_novnc_page("/a/vnc.html?x=/embed.js"));
        assert!(!is_novnc_page("/vnc.html/app.js"));
    }
}
