//! A bot's still portrait. Mirrors `packages/core/src/avatars/notification-avatar.ts` and what it
//! draws with. The art itself is taken from the TypeScript source.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use serde::Deserialize;

use super::colors::{contrast, mix};
use super::organic;
use super::random::seed;
use super::value::{Kind, Worn, is_stored, kind, own_clothes, picture, shown};
use rakazo_core::js::number_text;

type Text = Cow<'static, str>;

/// The colors of the page that a portrait stands on.
#[derive(Deserialize)]
struct Page {
    background: Text,
    foreground: Text,
}

/// A mascot in its parts: what each hat draws around everything else, and each thing it holds.
#[derive(Deserialize)]
struct Mascots {
    hats: HashMap<Text, (Text, Text)>,
    props: HashMap<Text, Text>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Art {
    light: Page,
    dark: Page,
    logo_eye: Text,
    logo: Text,
    shapes: Vec<Text>,
    birds: HashMap<Text, Text>,
    graphic: Mascots,
    matte: Mascots,
}

static ART: LazyLock<Option<Art>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../../generated/avatars.json")).ok());

/// Which page a portrait is for. Eyes cut out of a body show it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Appearance {
    Light,
    Dark,
}

/// What a bot looks like.
#[derive(Clone, Copy)]
pub struct Look<'a> {
    pub id: &'a str,
    /// The stored avatar: a color, a body in a color, or a picture.
    pub color: &'a str,
    /// The style it is drawn in, where that is not the original one.
    pub set: Option<&'a str>,
}

/// What to show for a bot.
#[derive(Debug, PartialEq, Eq)]
pub enum Portrait<'a> {
    /// The base64 of its own picture.
    Picture(&'a str),
    /// An SVG.
    Drawn(String),
}

/// Two eyes of one size, by their centers in the drawing's own coordinates.
struct Eyes {
    width: f64,
    height: f64,
    left: f64,
    right: f64,
    middle: f64,
}

const ORGANIC: Eyes = Eyes {
    width: 7.0,
    height: 24.0,
    left: -10.5,
    right: 10.5,
    middle: 0.0,
};
const CENTER: f64 = 114.2705;
const SHAPE: Eyes = Eyes {
    width: 15.0,
    height: 52.0,
    left: CENTER - 22.5,
    right: CENTER + 22.5,
    middle: CENTER - 8.0,
};
const LOGO: Eyes = Eyes {
    width: 10.4,
    height: 16.0,
    left: 40.5,
    right: 59.5,
    middle: 40.0,
};

impl Eyes {
    fn bars(&self, ink: &str) -> String {
        let bars = [self.left, self.right].map(|center| {
            format!(
                r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}"/>"#,
                number_text(center - self.width / 2.0),
                number_text(self.middle - self.height / 2.0),
                number_text(self.width),
                number_text(self.height),
                number_text(self.width / 2.0),
            )
        });
        format!(r#"<g fill="{ink}">{}</g>"#, bars.concat())
    }

    fn ovals(&self, ink: &str) -> String {
        let ovals = [self.left, self.right].map(|center| {
            format!(
                r#"<ellipse cx="{}" cy="{}" rx="{}" ry="{}"/>"#,
                number_text(center),
                number_text(self.middle),
                number_text(self.width / 2.0),
                number_text(self.height / 2.0),
            )
        });
        format!(r#"<g fill="{ink}">{}</g>"#, ovals.concat())
    }
}

impl Page {
    /// The eyes of a body, which are holes in it unless they would fade on some page.
    fn eyes(&self, body: &str) -> &str {
        let (white, black) = (contrast(body, "#FFFFFF"), contrast(body, "#000000"));
        let of = |color| contrast(color, "#FFFFFF");
        let is_dark = of(&self.background) > of(&self.foreground);
        let (darker, lighter) = if is_dark {
            (&self.background, &self.foreground)
        } else {
            (&self.foreground, &self.background)
        };
        if white < 2.4 {
            darker
        } else if black < 2.0 {
            lighter
        } else {
            &self.background
        }
    }

    fn logo_eyes<'a>(&'a self, own: &'a str, body: &str) -> &'a str {
        if contrast(body, own) >= 3.5 {
            own
        } else if contrast(body, &self.foreground) >= contrast(body, &self.background) {
            &self.foreground
        } else {
            &self.background
        }
    }
}

impl Mascots {
    fn wearing(&self, worn: Worn<'_>) -> Option<String> {
        let (before, after) = self.hats.get(worn.hat)?;
        let held = self.props.get(worn.prop)?;
        Some([before, held, after].map(|part| &**part).concat())
    }
}

/// A bot drawn as a mascot or a bird, where its style is one of these.
fn illustrated(art: &Art, look: Look<'_>) -> Option<String> {
    let Kind::Color(color, worn) = kind(look.color) else {
        return None;
    };
    let worn = worn.unwrap_or_else(|| own_clothes(look.id));
    let drawn = match look.set? {
        "birds" => art.birds.get(worn.outfit).map(|art| art.to_string()),
        "graphic" => art.graphic.wearing(worn),
        "matte" => art.matte.wearing(worn),
        _ => None,
    }?;
    let color = shown(look.id, color);
    let fill = match &*color {
        white if white.eq_ignore_ascii_case("#ffffff") => "#dde4ef",
        color => color,
    };
    let shades = [
        ("{fill}", fill.to_owned()),
        ("{dark}", mix(fill, 0.0, 0.24)),
        ("{light}", mix(fill, 255.0, 0.34)),
        ("{pale}", mix(fill, 255.0, 0.75)),
    ];
    let paint = |art: String, (name, shade): (&str, String)| art.replace(name, &shade);
    Some(shades.into_iter().fold(drawn, paint))
}

impl<'a> Look<'a> {
    /// The portrait, or nothing for a picture that is not kept in the avatar itself.
    pub fn portrait(self, page: Appearance) -> Option<Portrait<'a>> {
        if let Some((_, picture)) = picture(self.color) {
            return Some(Portrait::Picture(picture));
        }
        let art = ART.as_ref()?;
        if let Some(drawn) = illustrated(art, self) {
            return Some(Portrait::Drawn(drawn));
        }
        let page = match page {
            Appearance::Light => &art.light,
            Appearance::Dark => &art.dark,
        };
        let stored = is_stored(self.color).then(|| kind(self.color));
        let color = match &stored {
            Some(Kind::Shape(color, _) | Kind::Color(color, _)) => color,
            _ => self.color,
        };
        let color = shown(self.id, color);
        let (view, body) = if let Some(Kind::Shape(_, shape)) = stored {
            let path = art.shapes.get(shape)?;
            let eyes = SHAPE.bars(page.eyes(&color));
            let body = format!(r#"<path d="{path}" fill="{color}"/>{eyes}"#);
            ("-15 -15 259 259", body)
        } else if self.set == Some("rakazo") {
            let eyes = LOGO.ovals(page.logo_eyes(&art.logo_eye, &color));
            let path = &art.logo;
            let body = format!(
                r#"<g transform="translate(0 9)"><path d="{path}" fill="{color}"/>{eyes}</g>"#
            );
            ("0 0 100 100", body)
        } else {
            let seed = seed(self.id);
            let lean = i64::from(seed % 9) - 4;
            let (path, eyes) = (organic::path(seed), ORGANIC.bars(page.eyes(&color)));
            let body = format!(
                r#"<path d="{path}" fill="{color}"/><g transform="rotate({lean})">{eyes}</g>"#
            );
            ("-60 -60 120 120", body)
        };
        Some(Portrait::Drawn(format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="{view}">{body}</svg>"#
        )))
    }
}
