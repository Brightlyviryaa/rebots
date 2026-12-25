//! Background jobs, which commit or roll back with the change that asks for them. Mirrors the
//! writing half of `packages/adapters/src/runs/wakeups/wakeup.ts`.

use rakazo_core::js::json_text;
use rakazo_core::logging::current;
use rakazo_db::error::Error;
use rakazo_db::query::{Queries, Transaction};
use rakazo_db::value::Timestamp;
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

/// Asks for a job at `at`, in place of the one that already waits with this key.
pub async fn enqueue(
    tx: &Transaction,
    name: &str,
    payload: Map<String, Value>,
    key: &str,
    at: Timestamp,
) -> Result<(), Error> {
    let sql = "SELECT graphile_worker.add_job($1::text, $2::text::json,
        run_at => $3::text::timestamptz, job_key => $4::text)::text";
    let payload = json_text(&correlated(payload));
    tx.rows(sql, &[&name, &payload, &at.iso(), &key]).await?;
    Ok(())
}

/// Takes back the job with this key, if it still waits.
pub async fn cancel(tx: &Transaction, key: &str) -> Result<(), Error> {
    tx.rows("SELECT graphile_worker.remove_job($1::text)", &[&key])
        .await?;
    Ok(())
}
