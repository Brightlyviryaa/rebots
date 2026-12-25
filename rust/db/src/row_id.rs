//! Row ids. Mirrors `database/row-id.ts`.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use rakazo_core::failure::Failure;
use rakazo_core::js::base36;

use crate::value::Timestamp;

const BLOCK: u32 = 36 * 36 * 36 * 36;

struct Process {
    counter: AtomicU32,
    fingerprint: u32,
}

static PROCESS: OnceLock<Process> = OnceLock::new();

fn no_randomness(error: getrandom::Error) -> Failure {
    Failure::new(format!("the system gives no random numbers: {error}"))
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
    let time = base36(Timestamp::now().0.unsigned_abs(), 8);
    let count = base36(count.into(), 4);
    let fingerprint = base36(process.fingerprint.into(), 4);
    let random = base36(random, 8);
    Ok(format!("c{time}{count}{fingerprint}{random}"))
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
        assert_eq!(base36(35 + 36 * 10, 4), "00az");
    }
}
