//! Transactions that ask a provider hold a connection of the pool for as long as it takes to
//! answer. Mirrors `packages/db/src/billing/provider-transactions.ts`: those about the same
//! accounts run one at a time, which the database would have them do anyway, and all others share
//! half the pool, so that a slow provider never keeps other requests from it. Whoever waits does so
//! without a connection.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rakazo_core::locks::hold;
use tokio::sync::oneshot;
use tokio::time::timeout;

struct Waiter {
    key: String,
    admitted: oneshot::Sender<Entered>,
}

#[derive(Default)]
struct State {
    running: HashSet<String>,
    waiting: VecDeque<Waiter>,
}

struct Shared {
    slots: usize,
    state: Mutex<State>,
}

pub struct Gate(Arc<Shared>);

/// A place, which is free again once this is dropped.
pub struct Entered {
    shared: Arc<Shared>,
    key: String,
}

impl Drop for Entered {
    fn drop(&mut self) {
        let mut admitted = Vec::new();
        {
            let mut state = hold(&self.shared.state);
            state.running.remove(&self.key);
            state.waiting.retain(|waiter| !waiter.admitted.is_closed());
            while state.running.len() < self.shared.slots {
                let mut waiting = state.waiting.iter();
                let next = waiting.position(|waiter| !state.running.contains(&waiter.key));
                let Some(waiter) = next.and_then(|next| state.waiting.remove(next)) else {
                    break;
                };
                state.running.insert(waiter.key.clone());
                admitted.push(waiter);
            }
        }
        for Waiter { key, admitted } in admitted {
            let shared = self.shared.clone();
            // One who gave up meanwhile leaves at once, as what it was sent is dropped.
            drop(admitted.send(Entered { shared, key }));
        }
    }
}

impl Gate {
    /// For a pool of this size.
    pub fn new(pool: usize) -> Self {
        Self(Arc::new(Shared {
            slots: (pool / 2).max(1),
            state: Mutex::default(),
        }))
    }

    /// Nothing where it stayed closed that long.
    pub async fn enter(&self, key: &str, wait: Duration) -> Option<Entered> {
        let key = key.to_owned();
        let admitted = {
            let mut state = hold(&self.0.state);
            if state.running.len() < self.0.slots && state.running.insert(key.clone()) {
                let shared = self.0.clone();
                return Some(Entered { shared, key });
            }
            let (admitted, waits) = oneshot::channel();
            state.waiting.push_back(Waiter { key, admitted });
            waits
        };
        timeout(wait, admitted).await.ok()?.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: Duration = Duration::from_secs(60);

    #[tokio::test(start_paused = true)]
    async fn admits_in_turn_whose_key_is_free() {
        let gate = Gate::new(4);
        let first = gate.enter("a", LONG).await.unwrap();
        let second = gate.enter("b", LONG).await.unwrap();
        // The first has to wait for its own key, which lets the other one pass.
        let (same, other) = (gate.enter("a", LONG), gate.enter("c", LONG));
        let leaves = async {
            drop(second);
            tokio::time::sleep(Duration::from_secs(1)).await;
            assert!(gate.enter("d", Duration::ZERO).await.is_none());
            drop(first);
        };
        let (same, other, ()) = tokio::join!(same, other, leaves);
        assert!(same.is_some() && other.is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn who_gave_up_takes_no_place() {
        let gate = Gate::new(1);
        let first = gate.enter("a", LONG).await.unwrap();
        assert!(gate.enter("b", Duration::from_secs(2)).await.is_none());
        drop(first);
        assert!(gate.enter("c", Duration::ZERO).await.is_some());
        assert!(hold(&gate.0.state).running.is_empty());
    }
}
