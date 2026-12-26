//! How a tool server says that it wants a sign-in, in `www-authenticate`.

use http::header::WWW_AUTHENTICATE;
use url::Url;

use crate::answer::Answer;

#[derive(Default)]
pub struct Challenge {
    /// Where the server says who signs people in to it.
    pub metadata: Option<Url>,
    pub scope: Option<String>,
    pub error: Option<String>,
}

/// A field in quotes, or up to the next comma or space.
fn field(header: &str, name: &str) -> Option<String> {
    let start = format!("{name}=");
    let mut from = 0;
    while let Some(found) = header.get(from..).and_then(|rest| rest.find(&start)) {
        from += found + start.len();
        let rest = header.get(from..).unwrap_or_default();
        let quoted = rest.strip_prefix('"').and_then(|rest| rest.split_once('"'));
        if let Some((value, _)) = quoted.filter(|(value, _)| !value.is_empty()) {
            return Some(value.to_owned());
        }
        let bare = rest.split(|letter: char| letter == ',' || letter.is_whitespace());
        let bare = bare.into_iter().next().unwrap_or_default();
        if !bare.is_empty() {
            return Some(bare.to_owned());
        }
    }
    None
}

impl Challenge {
    pub fn of(answer: &Answer) -> Self {
        let Some(header) = answer.header(WWW_AUTHENTICATE) else {
            return Self::default();
        };
        let mut words = header.split(' ');
        let kind = words.next().unwrap_or_default();
        if !kind.eq_ignore_ascii_case("bearer") || words.next().is_none_or(str::is_empty) {
            return Self::default();
        }
        Self {
            metadata: field(&header, "resource_metadata").and_then(|it| Url::parse(&it).ok()),
            scope: field(&header, "scope"),
            error: field(&header, "error"),
        }
    }
}
