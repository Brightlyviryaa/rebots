//! Something that takes long to find out and holds for a while. Mirrors `createCatalogCache` in
//! `packages/adapters/src/providers/integration/composio/composio-catalog-cache.ts`.

use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use rakazo_core::failure::Failure;
use rakazo_core::locks::hold;
use rakazo_core::logging::inherit;
use tokio::time::Instant;

type Found<T> = Result<Arc<T>, Failure>;

/// What becomes of it once it is no longer fresh.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Old {
    /// It still answers while a new one is on its way.
    Serves,
    Waits,
}

struct State<T> {
    value: Option<(Arc<T>, Instant)>,
    loading: Option<Shared<BoxFuture<'static, Found<T>>>>,
}

pub struct Kept<T> {
    old: Old,
    state: Arc<Mutex<State<T>>>,
}

impl<T: Send + Sync + 'static> Kept<T> {
    pub fn new(old: Old) -> Self {
        let state = State {
            value: None,
            loading: None,
        };
        Self {
            old,
            state: Arc::new(Mutex::new(state)),
        }
    }

    pub fn forget(&self) {
        hold(&self.state).value = None;
    }

    /// Finds it out where it is not known, once for everyone who asks meanwhile. A failure is
    /// not kept.
    pub async fn get<F>(&self, load: impl FnOnce() -> F) -> Found<T>
    where
        F: Future<Output = Result<(T, Duration), Failure>> + Send + 'static,
    {
        let loading = {
            let mut state = hold(&self.state);
            let known = state.value.clone();
            if let Some((value, until)) = &known
                && *until > Instant::now()
            {
                return Ok(value.clone());
            }
            let loading = match &state.loading {
                Some(loading) => loading.clone(),
                None => state.loading.insert(self.start(load())).clone(),
            };
            if let Some((value, _)) = known
                && self.old == Old::Serves
            {
                return Ok(value);
            }
            loading
        };
        loading.await
    }

    /// Goes on when whoever asked first stops waiting. It ends by the limits of what it asks.
    fn start<F>(&self, load: F) -> Shared<BoxFuture<'static, Found<T>>>
    where
        F: Future<Output = Result<(T, Duration), Failure>> + Send + 'static,
    {
        let state = self.state.clone();
        let task = tokio::spawn(inherit(async move {
            let loaded = load.await;
            let mut state = hold(&state);
            state.loading = None;
            let (value, fresh) = loaded?;
            let value = Arc::new(value);
            state.value = Some((value.clone(), Instant::now() + fresh));
            Ok(value)
        }));
        let ended = async { task.await.unwrap_or_else(|error| Err(Failure::of(&error))) };
        ended.boxed().shared()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRESH: Duration = Duration::from_secs(60);

    async fn read(kept: &Kept<u8>, answer: Result<u8, Failure>) -> Option<u8> {
        let slow = || async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            answer.map(|value| (value, FRESH))
        };
        kept.get(slow).await.ok().map(|value| *value)
    }

    fn failed() -> Result<u8, Failure> {
        Err(Failure::new("down"))
    }

    #[tokio::test(start_paused = true)]
    async fn an_old_value_serves_until_a_new_one_is_there() {
        let kept = Kept::new(Old::Serves);
        assert_eq!(read(&kept, failed()).await, None);
        let both = tokio::join!(read(&kept, Ok(1)), read(&kept, Ok(2)));
        assert_eq!(both, (Some(1), Some(1)));
        tokio::time::advance(FRESH).await;
        assert_eq!(read(&kept, failed()).await, Some(1));
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(read(&kept, Ok(3)).await, Some(1));
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(read(&kept, failed()).await, Some(3));
    }

    #[tokio::test(start_paused = true)]
    async fn a_value_that_must_be_fresh_is_waited_for() {
        let kept = Kept::new(Old::Waits);
        assert_eq!(read(&kept, Ok(1)).await, Some(1));
        tokio::time::advance(FRESH).await;
        assert_eq!(read(&kept, Ok(2)).await, Some(2));
        kept.forget();
        assert_eq!(read(&kept, failed()).await, None);
    }
}
