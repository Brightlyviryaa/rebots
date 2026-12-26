//! The other sources of tools: APIs that describe themselves with OpenAPI or GraphQL.

mod checks;
pub mod graphql;
pub mod openapi;
mod schemas;
pub mod settings;
pub mod source;

use rakazo_core::failure::Failure;
use rakazo_core::yaml::Value;

use crate::failure::setup;

/// How many tools are made of one API.
const MOST_OPERATIONS: usize = 100;
/// How deep what is kept of an API may be nested, so that it can be read again.
const DEEPEST: usize = 100;

/// What an API can do, each part of it as a tool.
pub struct Tools {
    pub base: String,
    pub operations: serde_json::Value,
}

impl Tools {
    fn new(base: String, operations: &Value) -> Result<Self, Failure> {
        let operations = operations.json(DEEPEST);
        let operations = operations.ok_or_else(|| {
            setup("The API describes what it takes in more levels than can be kept")
        })?;
        Ok(Self { base, operations })
    }
}
