//! What a stored avatar says. Mirrors `packages/contracts/src/bots/bot-avatar.ts`.

use std::borrow::Cow;

use super::random::{at, first, hash};
use rakazo_core::js::length;

/// The palette, each with its name and the value it had before.
const PALETTE: [(&str, &str, &str, &str); 11] = [
    ("white", "Staff White", "#FFFFFF", ""),
    ("violet", "Executive Violet", "#A97EFE", "#8B5CF6"),
    ("green", "Emerald", "#00C972", "#10B981"),
    ("orange", "Forge Orange", "#FF781C", "#F97316"),
    ("cyan", "Cyber Cyan", "#1CC3B0", "#06B6D4"),
    ("blue", "Cobalt Blue", "#2A92FE", "#3B82F6"),
    ("yellow", "Amber Gold", "#FFAF38", "#EAB308"),
    ("brown", "Caramel Bronze", "#A27952", "#8D6E63"),
    ("red", "Crimson Red", "#FF3E51", "#EF4444"),
    ("magenta", "Neon Pink", "#FF5EB1", "#EC4899"),
    ("gray", "Slate Silver", "#94A3B8", "#64748B"),
];
const PROPS: [&str; 13] = [
    "mail", "search", "code", "coffee", "camera", "calendar", "book", "rocket", "record", "chart",
    "gift", "globe", "none",
];
const HATS: [&str; 7] = [
    "none",
    "headphones",
    "sprout",
    "wizard",
    "flower",
    "rain",
    "beanie",
];
const OUTFITS: [&str; 6] = ["pilot", "gardener", "dj", "artist", "sailor", "ranger"];
/// Where a bot's own picture is kept, before its Space, its id and the picture's version.
const FILES: &str = "/api/v1/bot-avatars/";
/// How many bodies there are to choose from by hand.
pub(super) const SHAPES: usize = 8;
/// How long a stored avatar may be, so that a photo does not bloat every list of bots.
const LONGEST: usize = 200_000;

/// What a drawn bot wears.
#[derive(Clone, Copy)]
pub(super) struct Worn<'a> {
    pub prop: &'a str,
    pub hat: &'a str,
    pub outfit: &'a str,
}

/// What a stored avatar is.
pub(super) enum Kind<'a> {
    Image,
    Shape(&'a str, usize),
    Color(&'a str, Option<Worn<'a>>),
    Other,
}

fn is_hex_color(text: &str) -> bool {
    let digits = text.strip_prefix('#').unwrap_or_default();
    matches!(digits.len(), 3 | 6) && digits.bytes().all(|digit| digit.is_ascii_hexdigit())
}

fn is_file(text: &str) -> bool {
    let word = |part: &str| {
        let letter = |letter: u8| letter.is_ascii_alphanumeric() || matches!(letter, b'_' | b'-');
        !part.is_empty() && part.bytes().all(letter)
    };
    let hash = |part: &str| {
        let digit = |digit: u8| matches!(digit, b'0'..=b'9' | b'a'..=b'f');
        part.len() == 32 && part.bytes().all(digit)
    };
    let path = text.strip_prefix(FILES).unwrap_or_default();
    match path.split('/').collect::<Vec<_>>()[..] {
        [space, bot, version] => word(space) && word(bot) && hash(version),
        _ => false,
    }
}

/// The color of a body that wears something, and what.
fn dressed(text: &str) -> Option<(&str, Worn<'_>)> {
    let (color, worn) = text.split_once("::wear_")?;
    let [prop, hat, outfit] = worn.split('.').collect::<Vec<_>>()[..] else {
        return None;
    };
    let is_known = PROPS.contains(&prop) && HATS.contains(&hat) && OUTFITS.contains(&outfit);
    let worn = Worn { prop, hat, outfit };
    (is_hex_color(color) && is_known).then_some((color, worn))
}

/// What a bot wears that nobody dressed.
pub(super) fn own_clothes(id: &str) -> Worn<'static> {
    let outfits = u32::try_from(OUTFITS.len()).unwrap_or(1);
    let own = usize::try_from(hash(id) % outfits).unwrap_or(0);
    Worn {
        prop: "none",
        hat: "none",
        outfit: OUTFITS.get(own).copied().unwrap_or_default(),
    }
}

fn in_palette(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    let found = PALETTE
        .iter()
        .find(|(id, label, ..)| *id == name || label.to_lowercase() == name);
    found.map(|(_, _, hex, _)| *hex)
}

/// The number of a body, of which any that is no such number is the first.
fn shape(text: &str) -> usize {
    let is_number = !text.is_empty() && text.bytes().all(|digit| digit.is_ascii_digit());
    let number = text.parse::<u64>().ok().filter(|_| is_number);
    let number = number.filter(|number| *number < 1 << 53).unwrap_or(0);
    usize::try_from(number).unwrap_or(0) % SHAPES
}

pub(super) fn kind(avatar: &str) -> Kind<'_> {
    if avatar.starts_with("data:image/") || is_file(avatar) {
        Kind::Image
    } else if let Some((color, rest)) = avatar.split_once("::shape_") {
        let number = rest.split("::shape_").next().unwrap_or_default();
        let color = if color.is_empty() { "#F97316" } else { color };
        Kind::Shape(color, shape(number))
    } else if let Some((color, worn)) = dressed(avatar) {
        Kind::Color(color, Some(worn))
    } else if is_hex_color(avatar) {
        Kind::Color(avatar, None)
    } else {
        in_palette(avatar).map_or(Kind::Other, |hex| Kind::Color(hex, None))
    }
}

pub(super) const WHITE: &str = PALETTE[0].2;

pub(super) fn colors() -> [&'static str; PALETTE.len()] {
    PALETTE.map(|(_, _, hex, _)| hex)
}

/// The color a bot is shown in, as one of the palette or its own.
pub(super) fn shown<'a>(id: &str, color: &'a str) -> Cow<'a, str> {
    let color = match kind(color) {
        Kind::Shape(inner, _) | Kind::Color(inner, _) if color.contains("::") => inner,
        _ => color,
    };
    if let Some(hex) = in_palette(color) {
        return hex.into();
    }
    let is = |hex: &str| !hex.is_empty() && hex.eq_ignore_ascii_case(color);
    let known = PALETTE
        .iter()
        .find(|(_, _, hex, before)| is(hex) || is(before));
    match known {
        Some((_, _, hex, _)) => (*hex).into(),
        None if is_hex_color(color) => color.into(),
        // The two halves of what the clients mix in cancel out here.
        None => at(&colors(), first(hash(id))).unwrap_or(WHITE).into(),
    }
}

/// A picture kept in the avatar itself, as its type and its base64.
pub fn picture(avatar: &str) -> Option<(&str, &str)> {
    let (kind, data) = avatar
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(";base64,"))?;
    let is_known = matches!(
        kind,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    );
    let digits = data.trim_end_matches('=');
    let is_base64 = |digit: u8| digit.is_ascii_alphanumeric() || matches!(digit, b'+' | b'/');
    let fits = avatar.len() <= LONGEST && data.len() - digits.len() <= 2;
    let is_picture = is_known && fits && !digits.is_empty() && digits.bytes().all(is_base64);
    is_picture.then_some((kind, data))
}

/// Whether an avatar is one that may be stored.
pub(super) fn is_stored(avatar: &str) -> bool {
    let fits = !avatar.is_empty() && length(avatar) <= LONGEST;
    fits && match kind(avatar) {
        Kind::Image => picture(avatar).is_some(),
        Kind::Shape(color, _) => {
            let (_, number) = avatar.split_once("::shape_").unwrap_or_default();
            let is_number =
                !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit());
            is_hex_color(color) && avatar.starts_with('#') && is_number
        }
        Kind::Color(..) => is_hex_color(avatar) || avatar.contains("::"),
        Kind::Other => false,
    }
}
