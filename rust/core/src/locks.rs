//! One lock per key, first come first served. A key takes no memory while nobody uses it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Locks state that is only held between awaits. A panic elsewhere does not make it unusable.
pub fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type Gate = Arc<tokio::sync::Mutex<()>>;

#[derive(Clone, Default)]
pub struct KeyedLocks(Arc<Mutex<HashMap<String, Gate>>>);

/// A place in one key's queue, given up when dropped.
struct Place {
    locks: KeyedLocks,
    key: String,
    gate: Option<Gate>,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut gates = hold(&self.locks.0);
        self.gate = None;
        if gates
            .get(&self.key)
            .is_some_and(|gate| Arc::strong_count(gate) == 1)
        {
            gates.remove(&self.key);
        }
    }
}

pub struct KeyedGuard {
    // Released before the place, which then sees whether anyone else waits.
    _held: tokio::sync::OwnedMutexGuard<()>,
    _place: Place,
}

impl KeyedLocks {
    pub async fn lock(&self, key: &str) -> KeyedGuard {
        let gate = hold(&self.0).entry(key.to_owned()).or_default().clone();
        let place = Place {
            locks: self.clone(),
            key: key.to_owned(),
            gate: Some(gate.clone()),
        };
        KeyedGuard {
            _held: gate.lock_owned().await,
            _place: place,
        }
    }

    /// Waits for everyone already in the key's queue.
    pub async fn settled(&self, key: &str) {
        if hold(&self.0).contains_key(key) {
            drop(self.lock(key).await);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        hold(&self.0).len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test(start_paused = true)]
    async fn serves_a_key_in_order_and_forgets_it() {
        let locks = KeyedLocks::default();
        let order = Arc::new(Mutex::new(Vec::new()));
        let mut tasks = Vec::new();
        for turn in 0..3 {
            let (locks, order) = (locks.clone(), order.clone());
            tasks.push(tokio::spawn(async move {
                let _held = locks.lock("a").await;
                tokio::time::sleep(Duration::from_secs(1)).await;
                hold(&order).push(turn);
            }));
            tokio::task::yield_now().await;
        }
        let _other = locks.lock("b").await;
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(*hold(&order), [0, 1, 2]);
        assert_eq!(locks.len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn forgets_a_key_whose_waiter_gave_up() {
        let locks = KeyedLocks::default();
        let held = locks.lock("a").await;
        let waiter = tokio::time::timeout(Duration::from_secs(1), locks.lock("a"));
        assert!(waiter.await.is_err());
        drop(held);
        assert_eq!(locks.len(), 0);
    }
}
