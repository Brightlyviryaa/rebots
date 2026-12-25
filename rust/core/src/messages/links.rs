//! The words a link shows. Mirrors `packages/contracts/src/text/link-label.ts`.

use std::borrow::Cow;

use url::Url;

use crate::js::{length, prefix, trim};
use crate::patterns::Pattern;

const LABEL_MAX: usize = 40;
const PATH_MIN: usize = 12;

/// A web address, unless the text is something else.
pub fn web_address(text: &str) -> Option<Url> {
    let url = Url::parse(text).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(url)
}

/// `decodeURI`, or the text itself where that throws.
fn decoded(text: &str) -> Cow<'_, str> {
    decode(text).unwrap_or(Cow::Borrowed(text))
}

fn decode(text: &str) -> Option<Cow<'_, str>> {
    /// What an address needs its escapes for stays escaped.
    const KEPT: &[u8] = b";/?:@&=+$,#";
    if !text.contains('%') {
        return Some(text.into());
    }
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('%') {
        let (before, escape) = rest.split_at(at);
        out.extend_from_slice(before.as_bytes());
        let digits = escape.get(1..3)?;
        let is_hex = digits.bytes().all(|digit| digit.is_ascii_hexdigit());
        let byte = u8::from_str_radix(digits, 16).ok().filter(|_| is_hex)?;
        match KEPT.contains(&byte) {
            true => out.extend_from_slice(escape.get(..3)?.as_bytes()),
            false => out.push(byte),
        }
        rest = escape.get(3..)?;
    }
    out.extend_from_slice(rest.as_bytes());
    String::from_utf8(out).ok().map(Cow::Owned)
}

/// An address as far as two of them are the same.
fn comparable(text: &str) -> String {
    let text = trim(text);
    let schemes = ["http://", "https://"].into_iter();
    let mut bare = schemes.filter_map(|scheme| {
        let start = text.get(..scheme.len())?;
        let is_there = start.eq_ignore_ascii_case(scheme);
        is_there.then(|| text.get(scheme.len()..)).flatten()
    });
    let bare = bare.next().unwrap_or(text);
    bare.strip_suffix('/').unwrap_or(bare).to_lowercase()
}

/// A label somebody wrote stays. One that only repeats the address becomes the host and the start
/// of the path.
pub fn label<'a>(text: &'a str, href: &str) -> Cow<'a, str> {
    static HIDDEN: Pattern = Pattern::new(r"[\p{Cc}\p{Cf}]", "u");
    let Some(url) = web_address(href) else {
        return Cow::Borrowed(text);
    };
    let label = comparable(text);
    if label != comparable(href) && label != comparable(&decoded(href)) {
        return Cow::Borrowed(text);
    }
    let host = url.host_str().unwrap_or_default();
    let host = match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.to_owned(),
    };
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let path = HIDDEN.without(&decoded(url.path().trim_end_matches('/')));
    let room = LABEL_MAX.saturating_sub(length(host)).max(PATH_MIN);
    if length(&path) <= room {
        return format!("{host}{path}").into();
    }
    format!("{host}{}…", prefix(&path, room - 1)).into()
}
