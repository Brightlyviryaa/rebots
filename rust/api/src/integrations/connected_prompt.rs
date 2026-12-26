//! What a bot is told once something it asked for is connected. Mirrors `appConnectedPrompt` and
//! `mcpConnectedPrompt` in `apps/api/src/bots/hidden-turns.prompt.ts`.

use rakazo_core::js::json_text;

/// `prefix` is what the names of its tools start with, where they are a tool server's.
pub fn app(name: &str, prefix: Option<&str>) -> String {
    let name = json_text(&name);
    let source = prefix.map(|prefix| format!(" Use tools prefixed with {}.", json_text(&prefix)));
    let source = source.unwrap_or_default();
    format!(
        "The user just connected {name} from the chat card.{source} Continue any unfinished work that was waiting for this app. If none remains, briefly confirm the connection."
    )
}

pub fn server(name: &str) -> String {
    let name = json_text(&name);
    format!(
        "The user just connected the MCP server {name} from its approval card, so its tools are available now. Carry on with what they asked for. If nothing is left to do, confirm in one short sentence."
    )
}
