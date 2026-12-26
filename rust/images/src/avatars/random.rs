//! Numbers that every client works out alike from a bot's id.

pub(super) fn hash(text: &str) -> u32 {
    let units = text.encode_utf16();
    units.fold(2_166_136_261, |hash: u32, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(16_777_619)
    })
}

/// The first number of the stream that starts from this seed.
pub(super) fn first(seed: u32) -> f64 {
    let value = seed.wrapping_add(1_831_565_813);
    let next = (value ^ (value >> 15)).wrapping_mul(1 | value);
    let next = next.wrapping_add((next ^ (next >> 7)).wrapping_mul(61 | next)) ^ next;
    f64::from(next ^ (next >> 14)) / 4_294_967_296.0
}

/// One of these by a number from 0 up to 1.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub(super) fn at<T: Copy>(options: &[T], random: f64) -> Option<T> {
    #[allow(clippy::cast_precision_loss)]
    let index = (random * options.len() as f64) as usize;
    options.get(index).copied()
}

/// What a body and how it holds its head come from.
pub(super) fn seed(id: &str) -> u32 {
    let hash = id.encode_utf16().fold(0_i32, |hash, unit| {
        (hash << 5).wrapping_sub(hash).wrapping_add(unit.into())
    });
    hash.unsigned_abs()
}

/// The body that clients draw for an id.
pub(super) fn family(id: &str) -> u32 {
    seed(id) % 10
}
