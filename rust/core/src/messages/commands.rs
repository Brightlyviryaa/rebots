//! Commands a person writes instead of pressing a button. Mirrors `parseMessagingCommand` in
//! `packages/core/src/messaging`.

use crate::js::{one_line, trim};

/// "Stop" in each language of the app.
const STOP: [&str; 23] = [
    "STOP",
    "STOP NOW",
    "STOPP",
    "STOPP JETZT",
    "DETENTE",
    "STOP NU",
    "ZATRZYMAJ",
    "PRZESTAŃ",
    "СТОП",
    "ОСТАНОВИСЬ",
    "停止",
    "ストップ",
    "止めて",
    "停下",
    "ARRÊTE",
    "PARE",
    "멈춰",
    "중지",
    "DUR",
    "रुको",
    "עצור",
    "תפסיק",
    "หยุด",
];

/// Whether the text asks to stop and nothing else.
pub fn is_stop(text: &str) -> bool {
    let said = one_line(&trim(text).to_uppercase());
    let said = said.trim_start_matches(['¡', '¿']);
    let ends = ['.', '!', '?', '…', '。', '！', '？', '।'];
    STOP.contains(&trim(said.trim_end_matches(ends)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_bare_word_stops() {
        for said in ["stop", " ¡Stop! ", "Stop  now.", "arrête", "停止。", "रुको।"] {
            assert!(is_stop(said), "{said}");
        }
        for said in ["", "stop it", "don't stop", "yes", "!stop"] {
            assert!(!is_stop(said), "{said}");
        }
    }
}
