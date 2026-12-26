//! What a bot is told once something it asked for is connected. Mirrors `appConnectedPrompt` in
//! `apps/api/src/bots/hidden-turns.prompt.ts`.

use rakazo_core::js::json_text;

pub fn app(name: &str) -> String {
    let name = json_text(&name);
    format!(
        "The user just connected {name} from the chat card. Continue any unfinished work that was waiting for this app. If none remains, briefly confirm the connection."
    )
}
