//! What people propose for the marketplace. Mirrors parts of `apps/api/src/routes/capabilities.ts`.

use rakazo_contract::value::Value;

use crate::integrations::submissions;
use crate::routes::given;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 2] = procedures![
    "marketplace/submissionCounts" => counts,
    "marketplace/submissions" => list,
];

async fn counts(call: Call, _: Value) -> Result<Value, Error> {
    submissions::counts(&call).await
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    submissions::list(&call, given(&input, "status")).await
}
