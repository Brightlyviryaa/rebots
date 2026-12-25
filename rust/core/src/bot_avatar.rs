//! The id and the color of a new bot, by which it looks unlike the others. Every client draws a
//! bot's body from its id, so choosing one chooses the look. Mirrors
//! `packages/db/src/bots/bot-avatar-choice.ts` with the avatars of `packages/core` and
//! `packages/contracts/src/bots/bot-avatar.ts`.

use crate::failure::Failure;
use crate::js::base36;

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

/// The body that no bot gets by itself.
const HEART: u32 = 6;
/// The bodies one can tell apart, without the heart.
const LOOKS: [u32; 8] = [0, 1, 2, 3, 4, 5, 7, 9];
/// How often an id is drawn for a wanted body before any other than the heart will do.
const ATTEMPTS: usize = 200;

/// A number from 0 up to 1, each as likely.
pub trait Random: FnMut() -> Result<f64, Failure> {}
impl<F: FnMut() -> Result<f64, Failure>> Random for F {}

pub struct Avatar {
    pub id: String,
    pub color: String,
}

/// What whoever makes the bot decided about its look.
#[derive(Default)]
pub struct Asked<'a> {
    pub id: Option<&'a str>,
    pub color: Option<&'a str>,
    pub family: Option<u32>,
}

/// What a stored avatar is.
enum Kind<'a> {
    Image,
    Shape(&'a str),
    Color(&'a str),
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

/// The color of a body that wears something.
fn dressed(text: &str) -> Option<&str> {
    let (color, worn) = text.split_once("::wear_")?;
    let mut parts = worn.split('.');
    let all = [&PROPS[..], &HATS, &OUTFITS];
    let known = all
        .into_iter()
        .all(|known| parts.next().is_some_and(|part| known.contains(&part)));
    (is_hex_color(color) && known && parts.next().is_none()).then_some(color)
}

fn in_palette(name: &str) -> Option<&'static str> {
    let name = name.to_lowercase();
    let found = PALETTE
        .iter()
        .find(|(id, label, ..)| *id == name || label.to_lowercase() == name);
    found.map(|(_, _, hex, _)| *hex)
}

fn kind(avatar: &str) -> Kind<'_> {
    if avatar.starts_with("data:image/") || is_file(avatar) {
        Kind::Image
    } else if let Some((color, _)) = avatar.split_once("::shape_") {
        Kind::Shape(if color.is_empty() { "#F97316" } else { color })
    } else if let Some(color) = dressed(avatar) {
        Kind::Color(color)
    } else if is_hex_color(avatar) {
        Kind::Color(avatar)
    } else {
        in_palette(avatar).map_or(Kind::Other, Kind::Color)
    }
}

fn hash(text: &str) -> u32 {
    let units = text.encode_utf16();
    units.fold(2_166_136_261, |hash: u32, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(16_777_619)
    })
}

/// The first number of the stream that starts from this seed.
fn first(seed: u32) -> f64 {
    let value = seed.wrapping_add(1_831_565_813);
    let next = (value ^ (value >> 15)).wrapping_mul(1 | value);
    let next = next.wrapping_add((next ^ (next >> 7)).wrapping_mul(61 | next)) ^ next;
    f64::from(next ^ (next >> 14)) / 4_294_967_296.0
}

/// One of these by a number from 0 up to 1.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn at<T: Copy>(options: &[T], random: f64) -> Option<T> {
    #[allow(clippy::cast_precision_loss)]
    let index = (random * options.len() as f64) as usize;
    options.get(index).copied()
}

const WHITE: &str = PALETTE[0].2;

fn colors() -> [&'static str; PALETTE.len()] {
    PALETTE.map(|(_, _, hex, _)| hex)
}

/// The color a bot is shown in, as one of the palette or its own.
fn shown(id: &str, color: &str) -> String {
    let color = match kind(color) {
        Kind::Shape(inner) | Kind::Color(inner) if color.contains("::") => inner,
        _ => color,
    };
    if let Some(hex) = in_palette(color) {
        return hex.to_owned();
    }
    let is = |hex: &str| !hex.is_empty() && hex.eq_ignore_ascii_case(color);
    let known = PALETTE
        .iter()
        .find(|(_, _, hex, before)| is(hex) || is(before));
    if let Some((_, _, hex, _)) = known {
        return (*hex).to_owned();
    }
    if is_hex_color(color) {
        return color.to_ascii_uppercase();
    }
    // The two halves of what the clients mix in cancel out here.
    let hex = at(&colors(), first(hash(id))).unwrap_or(WHITE);
    hex.to_owned()
}

/// The body that clients draw for an id.
fn family(id: &str) -> u32 {
    let hash = id.encode_utf16().fold(0_i32, |hash, unit| {
        (hash << 5).wrapping_sub(hash).wrapping_add(unit.into())
    });
    hash.unsigned_abs() % 10
}

/// Two of the bodies are round, and count as one.
fn look(id: &str) -> u32 {
    match family(id) {
        8 => 2,
        family => family,
    }
}

fn new_id(random: &mut impl Random, now: u64) -> Result<String, Failure> {
    let mut id = format!("c{}", base36(now, 8));
    for _ in 0..16 {
        let digits: [u32; 36] = std::array::from_fn(|digit| u32::try_from(digit).unwrap_or(0));
        let digit = at(&digits, random()?).and_then(|digit| char::from_digit(digit, 36));
        id.extend(digit);
    }
    Ok(id)
}

/// One of those used least, and among them rather one that is not to be avoided.
fn least_used<T: Copy + PartialEq>(
    options: &[T],
    used: &[T],
    random: &mut impl Random,
    avoid: &[T],
) -> Result<Option<T>, Failure> {
    let count = |option: &T| used.iter().filter(|used| *used == option).count();
    let fewest = options.iter().map(count).min();
    let least = options
        .iter()
        .filter(|option| Some(count(option)) == fewest);
    let least: Vec<T> = least.copied().collect();
    let free = least.iter().filter(|option| !avoid.contains(option));
    let free: Vec<T> = free.copied().collect();
    let options = if free.is_empty() { &least } else { &free };
    Ok(at(options, random()?))
}

/// An id whose body is `wanted`, or after many tries any but the heart.
fn balanced_id(wanted: u32, random: &mut impl Random, now: u64) -> Result<String, Failure> {
    let mut other = None;
    for _ in 0..ATTEMPTS {
        let id = new_id(random, now)?;
        if look(&id) == wanted {
            return Ok(id);
        }
        if family(&id) != HEART {
            other = Some(id);
        }
    }
    match other {
        Some(id) => Ok(id),
        None => id_where(|family| family != HEART, random, now),
    }
}

fn id_where(
    fits: impl Fn(u32) -> bool,
    random: &mut impl Random,
    now: u64,
) -> Result<String, Failure> {
    loop {
        let id = new_id(random, now)?;
        if fits(family(&id)) {
            return Ok(id);
        }
    }
}

/// Chooses them for a style that draws no body, whose color comes from the id.
pub fn seeded(asked: &Asked<'_>, random: &mut impl Random, now: u64) -> Result<Avatar, Failure> {
    let id = match (asked.id, asked.family) {
        (Some(id), _) => id.to_owned(),
        (None, Some(wanted)) => id_where(|family| family == wanted, random, now)?,
        (None, None) => id_where(|family| family != HEART, random, now)?,
    };
    let color = match asked.color {
        Some(color) => color,
        None => {
            let seed = hash(&format!("logo-avatar/color/v1/{id}"));
            at(&colors(), first(seed)).unwrap_or(WHITE)
        }
    };
    let color = color.to_owned();
    Ok(Avatar { id, color })
}

/// Chooses them for the original style, unlike the bots there are, given as ids and avatars.
pub fn organic(
    others: &[(String, String)],
    asked: &Asked<'_>,
    random: &mut impl Random,
    now: u64,
) -> Result<Avatar, Failure> {
    // A picture has neither a body nor a color, and a drawn shape no body.
    let others = others.iter().map(|(id, avatar)| match kind(avatar) {
        Kind::Image => (None, None),
        Kind::Shape(color) => (None, Some(shown(id, color))),
        Kind::Color(color) => (Some(look(id)), Some(shown(id, color))),
        Kind::Other => (Some(look(id)), None),
    });
    let others: Vec<_> = others.collect();
    let id = match (asked.id, asked.family) {
        (Some(id), _) => id.to_owned(),
        (None, Some(wanted)) => id_where(|family| family == wanted, random, now)?,
        (None, None) => {
            let looks: Vec<u32> = others.iter().filter_map(|(look, _)| *look).collect();
            let wanted = least_used(&LOOKS, &looks, random, &[])?.unwrap_or(LOOKS[0]);
            balanced_id(wanted, random, now)?
        }
    };
    if let Some(color) = asked.color {
        let color = color.to_owned();
        return Ok(Avatar { id, color });
    }
    let own = look(&id);
    let worn = |of: &dyn Fn(Option<u32>) -> bool| -> Vec<&str> {
        let worn = others.iter().filter(|(look, _)| of(*look));
        worn.filter_map(|(_, color)| color.as_deref()).collect()
    };
    let alike = worn(&|look| look == Some(own));
    let color = least_used(&colors(), &worn(&|_| true), random, &alike)?;
    let color = color.unwrap_or(WHITE).to_owned();
    Ok(Avatar { id, color })
}
