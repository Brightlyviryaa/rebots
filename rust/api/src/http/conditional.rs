//! Whether a client already has what it asks for. Mirrors `conditional-request.ts`.

use rakazo_core::js::{is_space, trim};

/// The first tag of a list and what follows it. Tags may hold commas.
fn first(list: &str) -> Option<(&str, &str)> {
    let list = list.trim_start_matches(is_space);
    let tag = list.strip_prefix("W/").unwrap_or(list).strip_prefix('"')?;
    let (tag, rest) = tag.split_once('"')?;
    let rest = rest.trim_start_matches(is_space);
    (rest.is_empty() || rest.starts_with(',')).then_some((tag, rest))
}

/// Whether an `If-None-Match` header names `tag`, weakly or not.
pub fn names(header: &str, tag: &str) -> bool {
    if trim(header) == "*" {
        return true;
    }
    let mut rest = header;
    loop {
        if let Some((own, after)) = first(rest) {
            if own == tag {
                return true;
            }
            rest = after;
        }
        let Some((_, after)) = rest.split_once(',') else {
            return false;
        };
        rest = after;
    }
}
