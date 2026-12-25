//! The shell commands that run a computer's screens. The TypeScript desktop runtime writes them;
//! `generated/desktop-commands.json` holds them with a mark wherever a value goes.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde_json::Value;

use crate::computer::names::digest;
use crate::generated::computer;

const FIRST_DEBUG_PORT: u32 = 9221;

/// Which X display and browser debugging port a screen uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub index: u32,
}

impl Layout {
    pub fn number(self) -> u32 {
        self.index + 1
    }

    pub fn display(self) -> String {
        format!(":{}", self.number())
    }

    pub fn debug_port(self) -> u32 {
        FIRST_DEBUG_PORT + self.number()
    }
}

/// The highest number of screens a computer can have.
pub fn max_screens() -> u32 {
    computer().max_display
}

fn key(value: &str) -> String {
    digest(value).get(..32).unwrap_or_default().to_owned()
}

pub fn browser_profile(screen: &str) -> String {
    format!(
        "/home/rakazo/.browser-profiles/chromium-bot-{}",
        key(screen)
    )
}

type Templates = HashMap<String, String>;

static TEMPLATES: LazyLock<(Templates, Templates)> = LazyLock::new(|| {
    let value: Value = serde_json::from_str(include_str!("../generated/desktop-commands.json"))
        .unwrap_or_default();
    let of = |key: &str| {
        let texts = value.get(key).and_then(Value::as_object);
        let texts = texts.into_iter().flatten();
        texts
            .filter_map(|(name, text)| Some((name.clone(), text.as_str()?.to_owned())))
            .collect()
    };
    (of("first"), of("other"))
});

/// Fills the marks in one pass, so a value that looks like a mark stays what it is.
fn fill(name: &str, layout: Option<Layout>, values: &[(&str, &str)]) -> String {
    let (first, other) = &*TEMPLATES;
    // Screen 0 is the display the image starts itself.
    let own = layout.filter(|layout| layout.index == 0);
    let template = own
        .and_then(|_| first.get(name))
        .or_else(|| other.get(name));
    let numbers =
        layout.map(|layout| (layout.number().to_string(), layout.debug_port().to_string()));
    let value = |mark: &str| match (mark, &numbers) {
        ("display", Some((display, _))) => Some(display.as_str()),
        ("debug", Some((_, debug))) => Some(debug.as_str()),
        _ => values
            .iter()
            .find(|(name, _)| *name == mark)
            .map(|(_, value)| *value),
    };
    let mut rest = template.map_or("exit 1", String::as_str);
    let mut filled = String::with_capacity(rest.len() + 1024);
    while let Some((before, after)) = rest.split_once("@@") {
        filled.push_str(before);
        match after.split_once("@@") {
            Some((mark, after)) if value(mark).is_some() => {
                filled.push_str(value(mark).unwrap_or_default());
                rest = after;
            }
            _ => {
                filled.push_str("@@");
                rest = after;
            }
        }
    }
    filled.push_str(rest);
    filled
}

pub fn ensure_screen(layout: Layout, screen: &str, view_token: &str) -> String {
    let values = [
        ("screen", key(screen)),
        ("view_token", view_token.to_owned()),
    ];
    fill(
        "ensureScreen",
        Some(layout),
        &values
            .each_ref()
            .map(|(name, value)| (*name, value.as_str())),
    )
}

/// Lets the holder of `token` control the screen. The token is one the routes checked: letters,
/// digits, `_` and `-`.
pub fn start_control(layout: Layout, token: &str) -> String {
    let values = [("control_key", &*key(token)), ("control_token", token)];
    fill("startControl", Some(layout), &values)
}

/// Ends control of the screen; with a token, only when that token holds it.
pub fn end_control(layout: Layout, token: Option<&str>) -> String {
    match token {
        Some(token) => fill("endControlOf", Some(layout), &[("control_token", token)]),
        None => fill("endControl", Some(layout), &[]),
    }
}

pub fn terminal(layout: Layout, control_token: &str, terminal_token: &str, cwd: &str) -> String {
    let values = [
        ("control_key", &*key(control_token)),
        ("control_token", control_token),
        ("terminal_token", terminal_token),
        // Every place it goes is inside single quotes.
        ("cwd", &*cwd.replace('\'', r#"'"'"'"#)),
    ];
    fill("terminal", Some(layout), &values)
}

pub fn stop_screen(layout: Layout, screen: &str) -> String {
    fill("stopScreen", Some(layout), &[("screen", &key(screen))])
}

/// Ends the ways into a screen and keeps its browser.
pub fn stop_transports(layout: Layout) -> String {
    fill("stopTransports", Some(layout), &[])
}

pub fn stop_browser(screen: &str) -> String {
    fill("stopBrowser", None, &[("screen", &key(screen))])
}

pub fn quiesce_browsers() -> String {
    fill("quiesceBrowsers", None, &[])
}

pub fn reset() -> String {
    fill("resetDesktop", None, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_the_ones_typescript_writes() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../generated/desktop-command-cases.json")).unwrap();
        assert!(cases.len() >= 40);
        for case in cases {
            let of = |key: &str| case[key].as_str().unwrap();
            let layout = Layout {
                index: u32::try_from(case["index"].as_u64().unwrap()).unwrap(),
            };
            let (screen, control) = (of("screenId"), of("controlToken"));
            let command = match of("command") {
                "ensureScreen" => ensure_screen(layout, screen, of("viewToken")),
                "startControl" => start_control(layout, control),
                "endControl" => end_control(layout, None),
                "endControlOf" => end_control(layout, Some(control)),
                "terminal" => terminal(layout, control, of("terminalToken"), of("cwd")),
                "stopScreen" => stop_screen(layout, screen),
                "stopTransports" => stop_transports(layout),
                "stopBrowser" => stop_browser(screen),
                "quiesceBrowsers" => quiesce_browsers(),
                "resetDesktop" => reset(),
                other => panic!("no command {other}"),
            };
            assert_eq!(
                digest(&command),
                of("sha256"),
                "{} {}",
                of("command"),
                layout.index
            );
        }
    }
}
