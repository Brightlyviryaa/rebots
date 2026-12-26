//! Shades of a color, and what reads on it. Mirrors the color functions of
//! `packages/core/src/avatars/{bot-avatar-colors,illustrated-avatar}.ts`.

use rakazo_core::js::round;

/// The three parts of `#abc` or `#aabbcc`.
fn channels(hex: &str) -> [f64; 3] {
    let digits = hex.trim_start_matches('#').as_bytes();
    let digit = |at: usize| {
        let digit = digits.get(at).copied().map(char::from);
        digit.and_then(|digit| digit.to_digit(16)).unwrap_or(0)
    };
    [0, 1, 2].map(|part| {
        f64::from(match digits.len() {
            3 => digit(part) * 17,
            _ => digit(part * 2) * 16 + digit(part * 2 + 1),
        })
    })
}

/// A color moved towards black (0) or white (255) by a share of the way.
pub(super) fn mix(hex: &str, target: f64, amount: f64) -> String {
    let [red, green, blue] = channels(hex).map(|part| {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let part = round(part * (1.0 - amount) + target * amount) as u8;
        part
    });
    format!("#{red:02x}{green:02x}{blue:02x}")
}

fn luminance(hex: &str) -> f64 {
    let [red, green, blue] = channels(hex).map(|part| {
        let part = part / 255.0;
        if part <= 0.03928 {
            part / 12.92
        } else {
            ((part + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

/// How well one color reads on another, as WCAG measures it.
pub(super) fn contrast(one: &str, other: &str) -> f64 {
    let (one, other) = (luminance(one), luminance(other));
    (one.max(other) + 0.05) / (one.min(other) + 0.05)
}
