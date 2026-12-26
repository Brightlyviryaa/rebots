//! Messages without credentials. Mirrors `sanitizeIntegrationError` in
//! `packages/adapters/src/providers/integration/composio/composio-errors.ts`.

use rakazo_core::failure::Failure;
use rakazo_core::patterns::Pattern;
use rakazo_mcp::failure::said;

static ASSIGNED: Pattern = Pattern::new(
    concat!(
        r#"(["']?\b(?:composio[_-]?api[_-]?key|access[_-]?token|refresh[_-]?token|id[_-]?token|"#,
        r#"session[_-]?token|client[_-]?secret|api[_-]?key|password|passwd|secret)\b["']?\s*[=:]\s*)"#,
        r#"(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|[^\s,&;}]+(?:;(?![A-Za-z0-9_]+[=:])[^\s,&;}]+)*)"#,
    ),
    "gi",
);
static KEY: Pattern = Pattern::new(
    r#"COMPOSIO_API_KEY(?!\s*[=:])\s+(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\S+)"#,
    "gi",
);
static LITERALS: [Pattern; 3] = [
    Pattern::new("ak_[A-Za-z0-9]+", "g"),
    Pattern::new("ck_[A-Za-z0-9]+", "g"),
    Pattern::new("sk-or-v1-[A-Za-z0-9]+", "g"),
];
static BEARER: Pattern = Pattern::new(r"Bearer\s+\S+", "gi");

pub fn without_credentials(message: &str) -> String {
    let mut text = ASSIGNED.replaced(message, Some(1), "\"[redacted]\"");
    text = KEY.replaced(&text, None, "COMPOSIO_API_KEY=[redacted]");
    for literal in &LITERALS {
        text = literal.replaced(&text, None, "[redacted]");
    }
    BEARER.replaced(&text, None, "Bearer [redacted]")
}

/// The same failure for others to read, without what caused it.
pub fn shown(failure: &Failure) -> Failure {
    Failure::new(without_credentials(&said(failure)))
}
