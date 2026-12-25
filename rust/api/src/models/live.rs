//! Keeps what model providers list now, so that a picker never waits long for one. Mirrors
//! `packages/adapters/src/runtime/pi/models/pi-live-cache.ts`.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::IndexMap;
use rakazo_core::locks::hold;
use tokio::sync::watch;
use tokio::time::{Instant, timeout};
use tokio_util::task::TaskTracker;

const MAX_ENTRIES: usize = 256;

/// What asking a provider came to.
pub enum Asked<T> {
    /// Nothing was asked, so that the next reader asks again.
    Not,
    Failed,
    Listed(Vec<T>),
}

#[derive(Clone, Copy)]
pub struct Times {
    /// How long a list holds.
    pub fresh: Duration,
    /// How long a failure is believed before anyone asks again.
    pub failed: Duration,
    /// How long a reader waits for the first list.
    pub wait: Duration,
    /// How long asking may take.
    pub deadline: Duration,
    /// How old the last good list may be.
    pub stale: Duration,
}

struct Kept<T> {
    models: Option<Arc<Vec<T>>>,
    until: Instant,
    fetched: Instant,
}

impl<T> Kept<T> {
    fn believed(&self, times: Times) -> Option<Arc<Vec<T>>> {
        let believed = self.fetched + times.stale > Instant::now();
        self.models.clone().filter(|_| believed)
    }
}

/// The outcome of asking, once there is one.
type Pending<T> = watch::Receiver<Option<Option<Arc<Vec<T>>>>>;

struct State<T> {
    kept: IndexMap<String, Kept<T>>,
    /// Those being asked, each with a number that a later one for the same key does not have.
    asking: HashMap<String, (u64, Pending<T>)>,
    asked: u64,
}

/// What providers list, by whom they were asked for.
pub struct Cache<T> {
    times: Times,
    state: Arc<Mutex<State<T>>>,
}

impl<T: Send + Sync + 'static> Cache<T> {
    pub fn new(times: Times) -> Self {
        let state = State {
            kept: IndexMap::new(),
            asking: HashMap::new(),
            asked: 0,
        };
        Self {
            times,
            state: Arc::new(Mutex::new(state)),
        }
    }

    /// Forgets what is kept under keys that start so, and what is being asked for them.
    pub fn forget(&self, prefix: &str) {
        let mut state = hold(&self.state);
        state.kept.retain(|key, _| !key.starts_with(prefix));
        state.asking.retain(|key, _| !key.starts_with(prefix));
    }

    /// What the provider lists. An old list answers at once while a new one is asked for, by one
    /// reader for all; only the first readers wait, and not for long.
    pub async fn read<F>(
        &self,
        tasks: &TaskTracker,
        key: String,
        ask: impl FnOnce() -> F,
    ) -> Option<Arc<Vec<T>>>
    where
        F: Future<Output = Asked<T>> + Send + 'static,
    {
        let (mut pending, old) = {
            let mut state = hold(&self.state);
            let kept = state.kept.get(&key);
            let old = kept.map(|kept| kept.believed(self.times));
            if kept.is_some_and(|kept| kept.until > Instant::now()) {
                return old.flatten();
            }
            let pending = state.asking.get(&key).map(|(_, pending)| pending.clone());
            let pending = match pending {
                Some(pending) => pending,
                None if state.asking.len() >= MAX_ENTRIES => return old.flatten(),
                None => self.start(&mut state, tasks, key, ask()),
            };
            (pending, old)
        };
        if let Some(old) = old {
            return old;
        }
        let listed = pending.wait_for(Option::is_some);
        let listed = timeout(self.times.wait, listed).await.ok()?.ok()?;
        listed.clone().flatten()
    }

    fn start(
        &self,
        state: &mut State<T>,
        tasks: &TaskTracker,
        key: String,
        asking: impl Future<Output = Asked<T>> + Send + 'static,
    ) -> Pending<T> {
        state.asked += 1;
        let number = state.asked;
        let (done, pending) = watch::channel(None);
        state.asking.insert(key.clone(), (number, pending.clone()));
        let (times, state) = (self.times, self.state.clone());
        tasks.spawn(async move {
            let asked = timeout(times.deadline, asking).await;
            let listed = finish(&state, &key, number, times, asked.unwrap_or(Asked::Failed));
            done.send_replace(Some(listed));
        });
        pending
    }
}

fn finish<T>(
    state: &Mutex<State<T>>,
    key: &str,
    number: u64,
    times: Times,
    asked: Asked<T>,
) -> Option<Arc<Vec<T>>> {
    let mut state = hold(state);
    // What was forgotten while it was asked stays forgotten.
    let own = state.asking.get(key).is_some_and(|(own, _)| *own == number);
    if !own {
        return None;
    }
    state.asking.remove(key);
    let models = match asked {
        Asked::Not => return None,
        Asked::Listed(models) if !models.is_empty() => Some(Arc::new(models)),
        Asked::Listed(_) | Asked::Failed => None,
    };
    let now = Instant::now();
    let kept = match &models {
        Some(_) => Kept {
            models: models.clone(),
            until: now + times.fresh,
            fetched: now,
        },
        None => {
            let last = state.kept.get(key);
            Kept {
                models: last.and_then(|last| last.believed(times)),
                until: now + times.failed,
                fetched: last.map_or(now, |last| last.fetched),
            }
        }
    };
    if !state.kept.contains_key(key) && state.kept.len() >= MAX_ENTRIES {
        state.kept.shift_remove_index(0);
    }
    state.kept.insert(key.into(), kept);
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    const TIMES: Times = Times {
        fresh: Duration::from_secs(60),
        failed: Duration::from_secs(10),
        wait: Duration::from_secs(1),
        deadline: Duration::from_secs(5),
        stale: Duration::from_secs(600),
    };

    async fn read(cache: &Cache<u8>, tasks: &TaskTracker, asked: Asked<u8>) -> Option<Vec<u8>> {
        let listed = cache.read(tasks, "key".into(), || async { asked }).await;
        listed.map(|listed| listed.to_vec())
    }

    #[tokio::test(start_paused = true)]
    async fn the_last_good_list_answers_until_it_is_too_old() {
        let (cache, tasks) = (Cache::new(TIMES), TaskTracker::new());
        let listed = |models: &[u8]| Asked::Listed(models.to_vec());
        assert_eq!(read(&cache, &tasks, Asked::Not).await, None);
        assert_eq!(read(&cache, &tasks, listed(&[1])).await, Some(vec![1]));
        assert_eq!(read(&cache, &tasks, listed(&[2])).await, Some(vec![1]));
        tokio::time::advance(Duration::from_secs(61)).await;
        assert_eq!(read(&cache, &tasks, Asked::Failed).await, Some(vec![1]));
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(read(&cache, &tasks, listed(&[3])).await, Some(vec![1]));
        tokio::time::advance(Duration::from_secs(600)).await;
        assert_eq!(read(&cache, &tasks, Asked::Failed).await, None);
        cache.forget("k");
        assert_eq!(read(&cache, &tasks, listed(&[4])).await, Some(vec![4]));
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_provider_keeps_nobody_waiting() {
        let (cache, tasks) = (Cache::new(TIMES), TaskTracker::new());
        let slow = || async {
            tokio::time::sleep(Duration::from_secs(3)).await;
            Asked::Listed(vec![1])
        };
        let start = Instant::now();
        assert_eq!(cache.read(&tasks, "key".into(), slow).await, None);
        assert_eq!(start.elapsed(), TIMES.wait);
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!(read(&cache, &tasks, Asked::Failed).await, Some(vec![1]));
    }
}
