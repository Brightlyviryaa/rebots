//! What people propose for the marketplace. Mirrors parts of `apps/api/src/routes/capabilities.ts`.

use rakazo_contract::value::Value;

use crate::integrations::plugins::{marketplace, review};
use crate::integrations::sources::skills;
use crate::integrations::submissions;
use crate::routes::given;
use crate::rpc::error::Error;
use crate::rpc::{Call, Handler, procedures};

pub const PROCEDURES: [(&str, Handler); 5] = procedures![
    "marketplace/catalog" => catalog,
    "marketplace/review" => decide,
    "marketplace/skillDirectorySearch" => search_skills,
    "marketplace/submissionCounts" => counts,
    "marketplace/submissions" => list,
];

async fn catalog(call: Call, input: Value) -> Result<Value, Error> {
    marketplace::catalog(&call, given(&input, "query")).await
}

async fn search_skills(call: Call, input: Value) -> Result<Value, Error> {
    skills::search(&call, given(&input, "query")).await
}

async fn decide(call: Call, input: Value) -> Result<Value, Error> {
    review::review(&call, &input).await
}

async fn counts(call: Call, _: Value) -> Result<Value, Error> {
    submissions::counts(&call).await
}

async fn list(call: Call, input: Value) -> Result<Value, Error> {
    submissions::list(&call, given(&input, "status")).await
}
