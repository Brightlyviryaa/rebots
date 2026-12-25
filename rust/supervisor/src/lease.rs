//! Which execution a screen belongs to. A lease is `<owner>:<fence>`; the higher fence is newer.
//! Ports `packages/core/src/node/screen-lease.ts`.

use rakazo_core::js::parse_number;

fn parts(lease: &str) -> (&str, f64) {
    let whole = |fence: &str| {
        let fence = parse_number(fence)?;
        (fence.fract() == 0.0 && fence >= 0.0).then_some(fence)
    };
    match lease.rsplit_once(':') {
        Some((owner, fence)) if !owner.is_empty() => match whole(fence) {
            Some(fence) => (owner, fence),
            None => (lease, 0.0),
        },
        _ => (lease, 0.0),
    }
}

/// Whether `incoming` may use a screen held by `existing`.
pub fn can_take(existing: Option<&str>, incoming: &str) -> bool {
    match existing.filter(|lease| !lease.is_empty()) {
        Some(existing) if existing != incoming => parts(incoming).1 > parts(existing).1,
        _ => true,
    }
}

/// Whether a release by `incoming` ends the hold of `existing`.
pub fn can_release(existing: Option<&str>, incoming: &str) -> bool {
    match existing.filter(|lease| !lease.is_empty()) {
        Some(existing) if existing != incoming => {
            let (current, next) = (parts(existing), parts(incoming));
            next.0 == current.0 && next.1 >= current.1
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newer_fences_take_and_own_ones_release() {
        assert!(can_take(None, "a:1"));
        assert!(can_take(Some("a:1"), "a:1"));
        assert!(can_take(Some("a:1"), "b:2"));
        assert!(!can_take(Some("a:2"), "b:2"));
        assert!(!can_take(Some("a:2"), "b"));
        assert!(can_release(Some("a:1"), "a:2"));
        assert!(!can_release(Some("a:2"), "a:1"));
        assert!(!can_release(Some("a:1"), "b:9"));
        assert!(can_release(Some("run:x:1"), "run:x:1"));
        assert!(!can_release(Some("a:-1"), "a:1"));
    }
}
