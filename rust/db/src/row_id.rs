//! Row ids. Mirrors `database/row-id.ts`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use rakazo_core::failure::Failure;

use crate::value::Timestamp;

const BLOCK: u32 = 36 * 36 * 36 * 36;
const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

struct Process {
    counter: AtomicU32,
    fingerprint: u32,
}

static PROCESS: OnceLock<Process> = OnceLock::new();

fn no_randomness(error: getrandom::Error) -> Failure {
    Failure::new(format!("the system gives no random numbers: {error}"))
}

/// The last `width` base-36 digits of a number.
fn push_digits(out: &mut String, mut value: u64, width: u32) {
    let mut digits: Vec<u8> = Vec::new();
    for _ in 0..width {
        let digit = usize::try_from(value % 36).unwrap_or_default();
        digits.push(DIGITS.get(digit).copied().unwrap_or(b'0'));
        value /= 36;
    }
    out.extend(digits.iter().rev().copied().map(char::from));
}

fn process() -> Result<&'static Process, Failure> {
    if let Some(process) = PROCESS.get() {
        return Ok(process);
    }
    let counter = getrandom::u32().map_err(no_randomness)? % BLOCK;
    let fingerprint = getrandom::u32().map_err(no_randomness)? % BLOCK;
    Ok(PROCESS.get_or_init(|| Process {
        counter: AtomicU32::new(counter),
        fingerprint,
    }))
}

/// Collision-resistant ids shaped like Prisma's `cuid()` defaults: 25 characters with a
/// time-ordered prefix. Encrypted rows need their id before the insert because the id is bound
/// into each ciphertext.
pub fn create() -> Result<String, Failure> {
    let process = process()?;
    let count = process.counter.fetch_add(1, Ordering::Relaxed) % BLOCK;
    let random = getrandom::u64().map_err(no_randomness)?;
    let mut id = String::with_capacity(25);
    id.push('c');
    push_digits(&mut id, Timestamp::now().0.unsigned_abs(), 8);
    push_digits(&mut id, count.into(), 4);
    push_digits(&mut id, process.fingerprint.into(), 4);
    push_digits(&mut id, random, 8);
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_are_distinct_and_ordered_by_time() {
        let ids: Vec<_> = (0..10_000).map(|_| create().unwrap()).collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
        assert!(ids.iter().all(|id| id.len() == 25 && id.starts_with('c')));
        assert!(ids[0][..9] <= ids[9_999][..9]);
        let mut text = String::new();
        push_digits(&mut text, 35 + 36 * 10, 4);
        assert_eq!(text, "00az");
    }
}
