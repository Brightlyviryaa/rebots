//! A bot's portrait, small enough to travel inside a notification. Mirrors the pictures of
//! `packages/adapters/src/notifications/notification-identity.ts`.

use base64::Engine;
use rakazo_core::failure::Failure;
use rakazo_core::js::BASE64;

use crate::avatars::drawing::Portrait;
use crate::raster::{draw, jpeg, photo};

/// Installed apps drop an avatar of over 1,400 characters of base64, and Android's one of over 96
/// pixels.
const MOST_BYTES: usize = 1_050;
/// The largest that fits is taken. Apple's phones draw it 40 points wide, so 40 pixels look blurry.
const SIDES: [u16; 3] = [96, 64, 40];
/// As wide as the circle is on a screen with three pixels a point.
const LARGE: u16 = 120;

/// The base64 of what fits.
#[derive(Clone, Default)]
pub struct Thumbnails {
    pub small: Option<String>,
    pub large: Option<String>,
}

/// The first of these sizes that fits.
fn fitting(
    sides: &[u16],
    encoded: &dyn Fn(u16) -> Result<Vec<u8>, Failure>,
) -> Result<Option<String>, Failure> {
    for side in sides {
        let encoded = encoded(*side)?;
        if encoded.len() <= MOST_BYTES {
            return Ok(Some(BASE64.encode(encoded)));
        }
    }
    Ok(None)
}

/// This takes a while, so keep it off the threads that answer requests.
pub fn thumbnails(portrait: &Portrait<'_>) -> Result<Thumbnails, Failure> {
    let both = |encoded: &dyn Fn(u16) -> Result<Vec<u8>, Failure>| {
        let small = fitting(&SIDES, encoded)?;
        let large = fitting(&[LARGE], encoded)?;
        Ok(Thumbnails { small, large })
    };
    match portrait {
        Portrait::Drawn(svg) => both(&|side| draw(svg, side.into())?.png()),
        Portrait::Picture(base64) => {
            let bytes = BASE64.decode(base64).map_err(|error| Failure::of(&error))?;
            let photo = photo(&bytes)?;
            both(&|side| jpeg(&photo, side))
        }
    }
}
