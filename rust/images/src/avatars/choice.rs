//! The id and the color of a new bot, by which it looks unlike the others. Every client draws a
//! bot's body from its id, so choosing one chooses the look. Mirrors
//! `packages/db/src/bots/bot-avatar-choice.ts`.

use super::random::{at, family, first, hash};
use super::value::{Kind, WHITE, colors, kind, shown as shown_color};
use rakazo_core::failure::Failure;
use rakazo_core::js::base36;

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

/// The color a bot is shown in, written as the palette writes its own.
fn shown(id: &str, color: &str) -> String {
    shown_color(id, color).to_ascii_uppercase()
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
        Kind::Shape(color, _) => (None, Some(shown(id, color))),
        Kind::Color(color, _) => (Some(look(id)), Some(shown(id, color))),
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
