//! What every line written while one piece of work runs carries, such as its request id.

use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};

use crate::failure::Failure;
use crate::locks::hold;

#[derive(Clone, Default)]
pub struct Fields {
    pub bindings: Map<String, Value>,
    /// The failure this work answered itself; its closing line carries it.
    pub error: Option<Failure>,
}

tokio::task_local! {
    static CONTEXT: Arc<Mutex<Fields>>;
}

/// The fields of the work this is called from. A task it starts does not inherit them; give it
/// its own with `scope`, or these with `inherit`.
pub fn current() -> Fields {
    CONTEXT
        .try_with(|context| hold(context).clone())
        .unwrap_or_default()
}

pub async fn scope<T>(fields: Fields, work: impl Future<Output = T>) -> T {
    CONTEXT.scope(Arc::new(Mutex::new(fields)), work).await
}

/// Lets a task started by the current work share its fields, both ways.
pub fn inherit<T>(work: impl Future<Output = T>) -> impl Future<Output = T> {
    let context = CONTEXT.try_with(Arc::clone).ok();
    async move {
        match context {
            Some(context) => CONTEXT.scope(context, work).await,
            None => work.await,
        }
    }
}

fn change(change: impl FnOnce(&mut Fields)) {
    // Outside any piece of work there is nothing to add to.
    let _ = CONTEXT.try_with(|context| change(&mut hold(context)));
}

pub fn enrich(key: &str, value: impl Into<Value>) {
    change(|fields| {
        fields.bindings.insert(key.to_owned(), value.into());
    });
}

/// The handler caught this failure and answers it itself, so nothing else reports it. The
/// request's closing line then carries it, and is a warning at least.
pub fn mark_request_failure(error: Failure) {
    change(|fields| fields.error = Some(error));
}
