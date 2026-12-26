//! Background jobs, which commit or roll back with the change that asks for them. Mirrors the
//! writing half of `packages/adapters/src/runs/wakeups/wakeup.ts`.

use rakazo_core::js::json_text;
use rakazo_core::logging::current;
use rakazo_db::error::Error;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::{Param, Timestamp};
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// The payload's field that ties a job's log lines to the request that asked for it. Its `v` is
/// `JOB_CORRELATION_VERSION`.
const CORRELATION: &str = "__rakazoLog";

fn correlated(mut payload: Map<String, Value>) -> Value {
    let fields = current().bindings;
    let known = |name: &str| fields.get(name).and_then(Value::as_str).map(str::to_owned);
    let trace = known("trace.id").filter(|trace| trace.len() == 32);
    let trace = trace.unwrap_or_else(|| Uuid::new_v4().simple().to_string());
    let mut correlation = json!({ "jobId": Uuid::new_v4().to_string(), "traceId": trace });
    if let (Some(span), Some(fields)) = (known("span.id"), correlation.as_object_mut()) {
        fields.insert("parentSpanId".into(), span.into());
    }
    let correlation = json!({ "v": 1, "correlation": correlation });
    payload.insert(CORRELATION.into(), correlation);
    payload.into()
}

/// A job to ask for.
pub struct Job<'a> {
    pub name: &'a str,
    pub payload: Map<String, Value>,
    /// By which a job takes the place of the one that waits, and can be taken back.
    pub key: Option<&'a str>,
    pub at: Timestamp,
    /// Jobs of one queue run one after another.
    pub queue: Option<&'a str>,
    /// How often it may be tried, where not as often as any other.
    pub attempts: Option<i16>,
}

impl<'a> Job<'a> {
    pub fn new(name: &'a str, payload: Map<String, Value>, key: &'a str, at: Timestamp) -> Self {
        Self {
            key: Some(key),
            ..Self::unnamed(name, payload, at)
        }
    }

    /// One that waits beside any other like it.
    pub fn unnamed(name: &'a str, payload: Map<String, Value>, at: Timestamp) -> Self {
        Self {
            name,
            payload,
            key: None,
            at,
            queue: None,
            attempts: None,
        }
    }
}

/// Asks for a job, in place of the one that already waits with its key.
pub async fn enqueue(tx: &Transaction, job: Job<'_>) -> Result<(), Error> {
    let Job {
        name,
        payload,
        key,
        at,
        queue,
        attempts,
    } = job;
    let sql = "SELECT graphile_worker.add_job($1::text, $2::text::json, queue_name => $5::text,
        run_at => $3::text::timestamptz, max_attempts => $6::text::int, job_key => $4::text)::text";
    let payload = json_text(&correlated(payload));
    let attempts = attempts.map(|attempts| attempts.to_string());
    let params: [&dyn Param; 6] = [&name, &payload, &at.iso(), &key, &queue, &attempts];
    tx.rows(sql, &params).await?;
    Ok(())
}

/// Takes back the job with this key, if it still waits.
pub async fn cancel(tx: &Transaction, key: &str) -> Result<(), Error> {
    tx.rows("SELECT graphile_worker.remove_job($1::text)", &[&key])
        .await?;
    Ok(())
}
