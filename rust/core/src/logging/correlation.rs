//! Ids that tie one request's lines together across services.
//! Mirrors `packages/logging/src/{ids,correlation}.ts`.

use uuid::Uuid;

pub struct Correlation {
    pub request_id: String,
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: Option<String>,
}

fn valid_request_id(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-".contains(&byte))
}

fn hex_id(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// The trace and span a caller sent, when it sent usable ones.
fn parse_traceparent(value: &str) -> Option<(&str, &str)> {
    let mut parts = value.trim().split('-');
    let (version, trace, span, flags) =
        (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let usable = |id: &str, length| hex_id(id, length) && id.bytes().any(|byte| byte != b'0');
    (parts.next().is_none()
        && version == "00"
        && usable(trace, 32)
        && usable(span, 16)
        && hex_id(flags, 2))
    .then_some((trace, span))
}

/// 64 random bits: a UUID's first half holds its version number.
fn new_span_id() -> String {
    let random = Uuid::new_v4().simple().to_string();
    let other = Uuid::new_v4().simple().to_string();
    format!(
        "{}{}",
        random.get(..8).unwrap_or_default(),
        other.get(..8).unwrap_or_default()
    )
}

fn new_trace_id() -> String {
    format!("{}{}", new_span_id(), new_span_id())
}

impl Correlation {
    pub fn establish(request_id: Option<&str>, traceparent: Option<&str>) -> Self {
        let incoming = traceparent.and_then(parse_traceparent);
        Self {
            request_id: request_id
                .filter(|id| valid_request_id(id))
                .map_or_else(|| Uuid::new_v4().to_string(), str::to_owned),
            trace_id: incoming.map_or_else(new_trace_id, |(trace, _)| trace.to_owned()),
            span_id: new_span_id(),
            parent_span_id: incoming.map(|(_, span)| span.to_owned()),
        }
    }

    pub fn traceparent(&self) -> String {
        format!("00-{}-{}-01", self.trace_id, self.span_id)
    }

    pub fn fields(&self) -> super::Fields {
        let mut fields = super::Fields::default();
        let ids = [
            ("request.id", Some(&self.request_id)),
            ("trace.id", Some(&self.trace_id)),
            ("span.id", Some(&self.span_id)),
            ("parent.span.id", self.parent_span_id.as_ref()),
        ];
        for (key, id) in ids {
            if let Some(id) = id {
                fields.bindings.insert(key.into(), id.as_str().into());
            }
        }
        fields
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continues_only_a_well_formed_trace() {
        let (trace, span) = ("a".repeat(32), "b".repeat(16));
        let good = Correlation::establish(Some("req-1"), Some(&format!(" 00-{trace}-{span}-01 ")));
        assert_eq!(good.request_id, "req-1");
        assert_eq!(good.trace_id, trace);
        assert_eq!(good.parent_span_id.as_deref(), Some(span.as_str()));
        assert_ne!(good.span_id, span);
        for bad in [
            format!("00-{}-{span}-01", "0".repeat(32)),
            format!("01-{trace}-{span}-01"),
            format!("00-{trace}-{span}-01-x"),
            format!("00-{}-{span}-01", "A".repeat(32)),
        ] {
            let fresh = Correlation::establish(Some("bad id\n"), Some(&bad));
            assert_ne!(fresh.trace_id, trace);
            assert!(hex_id(&fresh.trace_id, 32) && hex_id(&fresh.span_id, 16));
            assert_ne!(fresh.request_id, "bad id\n");
        }
    }
}
