//! What a run reads of a phone's answer. Mirrors
//! `packages/adapters/src/devices/execution/device-results.prompt.ts`.

use rakazo_contract::value::Value;
use serde_json::json;

/// What the run sees for a device's answer; it is also what the effect keeps.
pub fn tool_result(result: &Value) -> serde_json::Value {
    match result.at("status").as_str() {
        Some("permission_required") => json!({
            "error": "Usage access is off on that phone. Ask the user to allow it from Rakazo's settings on the phone.",
        }),
        Some("unavailable") => json!({
            "error": "The phone could not read its app usage just now.",
        }),
        _ => result.clone().into(),
    }
}
