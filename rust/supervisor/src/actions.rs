//! Steps on a computer's screen: what callers may send and the commands that do them.

use std::sync::LazyLock;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use rakazo_core::failure::Failure;
use rakazo_core::js::{number, number_text, round, trim};
use rakazo_core::paths;
use regress::Regex;
use serde_json::{Value, json};

use crate::check::{Checked, Invalid, Object};
use crate::computer::{HOME, label};
use crate::desktop::Layout;
use crate::generated::computer;

pub const MAX_ACTIONS: usize = 24;
/// Label of computers whose control service takes aimed and sideways scrolls.
const AIMED_SCROLL_LABEL: &str = "rakazo.control.aimedScroll";
const MAX_WAIT_MS: f64 = 5_000.0;
const CONTROL_BASE_MS: f64 = 15_000.0;
/// How long the control service waits for one window to come to the front.
const FOCUS_MS: f64 = 13_400.0;
/// The characters `pathToFileURL` keeps.
const FILE_PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'!')
    .remove(b'$')
    .remove(b'&')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'*')
    .remove(b'+')
    .remove(b',')
    .remove(b'-')
    .remove(b'.')
    .remove(b'/')
    .remove(b':')
    .remove(b';')
    .remove(b'=')
    .remove(b'@')
    .remove(b'_');

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Press {
    Move,
    Down,
    Up,
    Click,
}

/// What a person can do to the screen directly.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    Key {
        key: String,
        modifiers: Vec<String>,
    },
    Pointer {
        x: f64,
        y: f64,
        right: bool,
        press: Press,
    },
    Clipboard {
        text: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Input(Input),
    Scroll {
        direction: Direction,
        amount: Option<f64>,
        at: Option<(f64, f64)>,
    },
    Wait {
        ms: f64,
    },
    Open {
        path: String,
    },
    /// Starts an application, or brings its window to the front when `focus` is set.
    Launch {
        application: String,
        uri: Option<String>,
        focus: bool,
    },
}

fn texts(object: &Object, name: &str) -> Checked<Vec<String>> {
    let Some(value) = object.maybe(name) else {
        return Ok(Vec::new());
    };
    let items = value.as_array().ok_or(Invalid)?;
    let text = |item: &Value| item.as_str().map(str::to_owned).ok_or(Invalid);
    items.iter().map(text).collect()
}

fn is_right(object: &Object) -> Checked<bool> {
    Ok(object.maybe_one_of("button", &["left", "right"])? == Some("right"))
}

fn press(name: &str) -> Checked<Press> {
    Ok(match name {
        "move" => Press::Move,
        "down" => Press::Down,
        "up" => Press::Up,
        "click" => Press::Click,
        _ => return Err(Invalid),
    })
}

impl Input {
    /// A person's input, where everything but the kind may be left out.
    pub fn parse(value: &Value) -> Checked<Self> {
        let object = Object::of(value)?;
        // Every field is checked, also those the kind does not use.
        let kind = object.one_of("kind", &["key", "pointer", "clipboard"])?;
        let key = object.maybe_text("key")?.unwrap_or_default().to_owned();
        let modifiers = texts(&object, "modifiers")?;
        let x = object.maybe_number("x")?.unwrap_or(0.0);
        let y = object.maybe_number("y")?.unwrap_or(0.0);
        let right = is_right(&object)?;
        let press = object.maybe_text("type")?.map_or(Ok(Press::Click), press)?;
        let text = object.maybe_text("text")?.unwrap_or_default().to_owned();
        Ok(match kind {
            "key" => Self::Key { key, modifiers },
            "clipboard" => Self::Clipboard { text },
            _ => Self::Pointer { x, y, right, press },
        })
    }

    pub fn command(&self) -> Vec<String> {
        let own = |parts: &[&str]| parts.iter().map(|part| (*part).to_owned()).collect();
        match self {
            Self::Key { key, modifiers } => {
                let mut keys: Vec<&str> = modifiers.iter().map(|key| key_name(key)).collect();
                keys.push(key_name(key));
                own(&["xdotool", "key", "--clearmodifiers", &keys.join("+")])
            }
            Self::Clipboard { text } => own(&["xdotool", "type", "--clearmodifiers", "--", text]),
            Self::Pointer { x, y, right, press } => {
                let button = if *right { "3" } else { "1" };
                let (x, y) = (&*number_text(*x), &*number_text(*y));
                match press {
                    Press::Move => own(&["xdotool", "mousemove", "--", x, y]),
                    Press::Down => own(&["xdotool", "mousemove", "--", x, y, "mousedown", button]),
                    Press::Up => own(&["xdotool", "mouseup", button]),
                    Press::Click => own(&["xdotool", "mousemove", "--", x, y, "click", button]),
                }
            }
        }
    }
}

/// The X name of a key.
fn key_name(key: &str) -> &str {
    match key.to_lowercase().as_str() {
        "enter" | "return" => "Return",
        "esc" | "escape" => "Escape",
        "space" => "space",
        "tab" => "Tab",
        "backspace" => "BackSpace",
        "ctrl" | "control" => "ctrl",
        "alt" => "alt",
        "shift" => "shift",
        "meta" | "cmd" | "super" => "super",
        "pagedown" | "page_down" | "pgdn" => "Page_Down",
        "pageup" | "page_up" | "pgup" => "Page_Up",
        "arrowup" | "up" => "Up",
        "arrowdown" | "down" => "Down",
        "arrowleft" | "left" => "Left",
        "arrowright" | "right" => "Right",
        "delete" | "del" => "Delete",
        "home" => "Home",
        "end" => "End",
        "insert" | "ins" => "Insert",
        _ => key,
    }
}

impl Action {
    pub fn parse(value: &Value) -> Checked<Self> {
        let object = Object::of(value)?;
        let own = |name| object.text(name).map(str::to_owned);
        Ok(match object.text("kind")? {
            "key" => Self::Input(Input::Key {
                key: own("key")?,
                modifiers: texts(&object, "modifiers")?,
            }),
            "pointer" => Self::Input(Input::Pointer {
                x: object.number("x")?,
                y: object.number("y")?,
                right: is_right(&object)?,
                press: press(object.text("type")?)?,
            }),
            "clipboard" => Self::Input(Input::Clipboard { text: own("text")? }),
            "scroll" => {
                let direction = match object.text("direction")? {
                    "up" => Direction::Up,
                    "down" => Direction::Down,
                    "left" => Direction::Left,
                    "right" => Direction::Right,
                    _ => return Err(Invalid),
                };
                Self::Scroll {
                    direction,
                    amount: object.maybe_number("amount")?,
                    at: object.maybe_number("x")?.zip(object.maybe_number("y")?),
                }
            }
            "wait" => Self::Wait {
                ms: object.number("ms")?,
            },
            "open" => Self::Open { path: own("path")? },
            kind @ ("launch" | "focus") => Self::Launch {
                application: own("application")?,
                uri: object.maybe_text("uri")?.map(str::to_owned),
                focus: kind == "focus",
            },
            _ => return Err(Invalid),
        })
    }

    fn argv(&self, layout: Layout, profile: &str) -> Result<Vec<String>, Failure> {
        let mut argv = vec!["env".to_owned(), format!("DISPLAY={}", layout.display())];
        let profile = || format!("RAKAZO_BROWSER_PROFILE={profile}");
        match self {
            Self::Input(input) => argv.extend(input.command()),
            Self::Wait { .. } => {}
            Self::Scroll {
                direction,
                amount,
                at,
            } => {
                argv.push("xdotool".into());
                // The pointer moves there first, so the wheel scrolls what is under it.
                if let Some((x, y)) = at {
                    argv.extend(["mousemove".into(), "--".into()]);
                    argv.extend([number_text(round(*x)), number_text(round(*y))]);
                }
                let turns = round(amount.unwrap_or(3.0)).clamp(1.0, 20.0);
                let wheel = match direction {
                    Direction::Up => "4",
                    Direction::Down => "5",
                    Direction::Left => "6",
                    Direction::Right => "7",
                };
                argv.extend([
                    "click".into(),
                    "--repeat".into(),
                    number_text(turns),
                    wheel.into(),
                ]);
            }
            Self::Open { path } => {
                argv.push(profile());
                if is_web_url(path) {
                    argv.extend(["xdg-open".into(), path.clone()]);
                } else {
                    let target = in_home(&relative(path)?);
                    let target = utf8_percent_encode(&target, FILE_PATH);
                    argv.extend(["rakazo-browser".into(), format!("file://{target}")]);
                }
            }
            Self::Launch {
                application,
                uri,
                focus,
            } => {
                let browser = computer().browsers.contains(&application.to_lowercase());
                if browser {
                    argv.push(profile());
                }
                // The image's wrapper raises a matching window or starts an allowed launcher.
                if *focus {
                    argv.push("rakazo-focus-or-launch".into());
                }
                argv.push(
                    if browser {
                        "rakazo-browser"
                    } else {
                        application
                    }
                    .to_owned(),
                );
                argv.extend(uri.clone().filter(|uri| !uri.is_empty()));
            }
        }
        Ok(argv)
    }

    fn step(&self, layout: Layout, profile: &str) -> Result<Value, Failure> {
        if let Self::Wait { ms } = self {
            return Ok(json!({ "waitMs": number(ms.clamp(0.0, MAX_WAIT_MS)) }));
        }
        Ok(json!({ "argv": self.argv(layout, profile)? }))
    }
}

fn is_web_url(path: &str) -> bool {
    ["http://", "https://"].iter().any(|scheme| {
        let start = path.get(..scheme.len());
        start.is_some_and(|start| start.eq_ignore_ascii_case(scheme))
    })
}

pub fn steps(actions: &[Action], layout: Layout, profile: &str) -> Result<Value, Failure> {
    let steps = actions.iter().map(|action| action.step(layout, profile));
    steps.collect::<Result<Vec<_>, _>>().map(Value::from)
}

/// Whether a computer's control service can run these actions. One built before aimed and sideways
/// scrolls refuses them halfway, after earlier steps have run.
pub fn control_handles(info: &Value, actions: &[Action]) -> bool {
    label(info, AIMED_SCROLL_LABEL) == Some("1")
        || !actions.iter().any(|action| {
            matches!(
                action,
                Action::Scroll { at: Some(_), .. }
                    | Action::Scroll {
                        direction: Direction::Left | Direction::Right,
                        ..
                    }
            )
        })
}

/// How long the control service may take, in milliseconds.
pub fn control_timeout_ms(actions: &[Action], settle_ms: f64) -> f64 {
    let wait = |ms: f64| ms.clamp(0.0, MAX_WAIT_MS);
    let each = actions.iter().map(|action| match action {
        Action::Wait { ms } => wait(*ms),
        Action::Launch { focus: true, .. } => FOCUS_MS,
        _ => 0.0,
    });
    #[allow(clippy::cast_precision_loss)]
    let most = CONTROL_BASE_MS + MAX_ACTIONS as f64 * FOCUS_MS + MAX_WAIT_MS;
    (CONTROL_BASE_MS + each.sum::<f64>() + wait(settle_ms)).min(most)
}

/// A path inside the computer's home, written without `.` and leading slashes; `..` is refused.
pub fn relative(path: &str) -> Result<String, Failure> {
    let path = path.replace('\\', "/");
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.contains(&"..") {
        return Err(Failure::new("path escapes the computer workspace"));
    }
    Ok(parts.join("/"))
}

pub fn in_home(relative: &str) -> String {
    paths::join(&[HOME, relative])
}

/// Reads what the capture script printed about the screen.
pub fn observation(output: &str) -> Result<Value, Failure> {
    static PATTERNS: LazyLock<Option<[Regex; 7]>> = LazyLock::new(|| {
        let line = |pattern| Regex::with_flags(pattern, "m").ok();
        Some([
            line(r"^GEOM\s+(\d+)\s+(\d+)$")?,
            line(r"^CURSOR\s+(.+)$")?,
            line(r"X=(\d+)")?,
            line(r"Y=(\d+)")?,
            line(r"^WINDOW\s*(.*)$")?,
            line(r"^TITLE\s*(.*)$")?,
            line(r"^IMAGE\s+([A-Za-z0-9+/=]+)$")?,
        ])
    });
    fn group<'t>(pattern: &Regex, text: &'t str, at: usize) -> Option<&'t str> {
        text.get(pattern.find(text)?.group(at)?)
    }
    let Some([geometry, cursor, cursor_x, cursor_y, window, title, image]) = &*PATTERNS else {
        return Err(Failure::new("screen capture could not be read"));
    };
    let numeric = |text: Option<&str>| text.and_then(|text| text.parse::<f64>().ok());
    let image =
        group(image, output, 1).ok_or_else(|| Failure::new("screen capture returned no image"))?;
    let mut seen = json!({
        "image": image,
        "mimeType": "image/png",
        "width": number(numeric(group(geometry, output, 1)).unwrap_or(1280.0)),
        "height": number(numeric(group(geometry, output, 2)).unwrap_or(800.0)),
    });
    let Some(fields) = seen.as_object_mut() else {
        return Ok(seen);
    };
    let place = group(cursor, output, 1).unwrap_or_default();
    let (x, y) = (group(cursor_x, place, 1), group(cursor_y, place, 1));
    if let Some((x, y)) = numeric(x).zip(numeric(y)) {
        fields.insert("cursor".into(), json!({ "x": number(x), "y": number(y) }));
    }
    let named = |pattern| {
        group(pattern, output, 1)
            .map(trim)
            .filter(|text| !text.is_empty())
    };
    if let Some(id) = named(window) {
        let mut active = json!({ "id": id });
        if let Some((active, title)) = active.as_object_mut().zip(named(title)) {
            active.insert("title".into(), title.into());
        }
        fields.insert("activeWindow".into(), active);
    }
    Ok(seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Layout = Layout { index: 1 };

    fn step(action: Value) -> String {
        let action = Action::parse(&action).unwrap_or_else(|_| panic!("refused {action}"));
        steps(&[action], SCREEN, "/p").unwrap()[0].to_string()
    }

    // Expected steps come from containerActionStep in supervisor-logic.ts.
    #[test]
    fn writes_the_steps_typescript_writes() {
        let env = r#"{"argv":["env","DISPLAY=:2","#;
        let cases = [
            (
                json!({ "kind": "key", "key": "PageDown", "modifiers": ["Control", "é"] }),
                format!(r#"{env}"xdotool","key","--clearmodifiers","ctrl+é+Page_Down"]}}"#),
            ),
            (
                json!({ "kind": "pointer", "x": -1.5, "y": 1e21, "type": "down", "button": "right" }),
                format!(r#"{env}"xdotool","mousemove","--","-1.5","1e+21","mousedown","3"]}}"#),
            ),
            (
                json!({ "kind": "scroll", "direction": "left", "amount": 99, "x": 1.5, "y": 2 }),
                format!(
                    r#"{env}"xdotool","mousemove","--","2","2","click","--repeat","20","6"]}}"#
                ),
            ),
            (
                json!({ "kind": "wait", "ms": 1e9 }),
                r#"{"waitMs":5000}"#.into(),
            ),
            (
                json!({ "kind": "open", "path": "/./a b//é#.pdf" }),
                format!(
                    r#"{env}"RAKAZO_BROWSER_PROFILE=/p","rakazo-browser","file:///home/rakazo/a%20b/%C3%A9%23.pdf"]}}"#
                ),
            ),
            (
                json!({ "kind": "open", "path": "HTTPS://a.example/ b" }),
                format!(r#"{env}"RAKAZO_BROWSER_PROFILE=/p","xdg-open","HTTPS://a.example/ b"]}}"#),
            ),
            (
                json!({ "kind": "focus", "application": "Chrome", "uri": "" }),
                format!(
                    r#"{env}"RAKAZO_BROWSER_PROFILE=/p","rakazo-focus-or-launch","rakazo-browser"]}}"#
                ),
            ),
            (
                json!({ "kind": "launch", "application": "gimp", "uri": "x" }),
                format!(r#"{env}"gimp","x"]}}"#),
            ),
        ];
        for (action, expected) in cases {
            assert_eq!(step(action), expected);
        }
        let escape = Action::Open {
            path: "a/../../etc".into(),
        };
        assert!(steps(&[escape], SCREEN, "/p").is_err());
        for refused in [
            json!({ "kind": "key" }),
            json!({ "kind": "wait", "ms": "5" }),
            json!({ "kind": "scroll", "direction": "in" }),
            json!({ "kind": "launch", "application": "a", "uri": null }),
            json!({ "kind": "other" }),
        ] {
            assert!(Action::parse(&refused).is_err(), "{refused}");
        }
    }

    #[test]
    fn old_control_services_get_no_new_scrolls() {
        let scroll = |value: Value| [Action::parse(&value).unwrap_or(Action::Wait { ms: 0.0 })];
        let aimed = scroll(json!({ "kind": "scroll", "direction": "up", "x": 1, "y": 1 }));
        let plain = scroll(json!({ "kind": "scroll", "direction": "up", "x": 1 }));
        let new = json!({ "Config": { "Labels": { AIMED_SCROLL_LABEL: "1" } } });
        assert!(control_handles(&new, &aimed));
        assert!(!control_handles(&json!({}), &aimed));
        assert!(control_handles(&json!({}), &plain));
    }

    #[test]
    fn reads_a_captured_screen() {
        let output = "noise\nGEOM 1024 768\nCURSOR X=5 Y=6 SCREEN=0 \nWINDOW 42\nTITLE  A page \nIMAGE aGk=\n";
        assert_eq!(
            observation(output).unwrap(),
            json!({ "image": "aGk=", "mimeType": "image/png", "width": 1024, "height": 768,
                "cursor": { "x": 5, "y": 6 }, "activeWindow": { "id": "42", "title": "A page" } })
        );
        assert!(observation("GEOM 1 1\nIMAGE \n").is_err());
    }
}
