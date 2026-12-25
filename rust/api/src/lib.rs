//! The API. It answers the procedures ported so far itself and passes every other request on to
//! the TypeScript API behind it; `rust/README.md` says how the two are kept in step.

pub mod auth;
pub mod bots;
pub mod config;
pub mod http;
mod jobs;
mod memory;
mod organizations;
pub mod realtime;
mod routes;
pub mod rpc;
pub mod server;
mod stored;
