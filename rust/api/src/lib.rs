//! The API. It answers the procedures ported so far itself and passes every other request on to
//! the TypeScript API behind it; `rust/README.md` says how the two are kept in step.

mod accounts;
mod approvals;
mod artifacts;
pub mod auth;
mod availability;
pub mod bots;
mod computers;
pub mod config;
mod favicons;
pub mod http;
mod inbox;
mod integrations;
mod jobs;
mod mail;
mod memory;
mod messaging;
mod models;
mod onboarding;
mod organizations;
mod pages;
mod push;
pub mod realtime;
mod releases;
mod roster;
mod routes;
mod routines;
pub mod rpc;
mod runs;
pub mod server;
mod skills;
mod spaces;
mod storage;
mod stored;
mod threads;
mod tickets;
mod time_zones;
mod updater;
mod vault;

pub use integrations::connections::{Apps, Providers};
pub use integrations::plugins;
pub use integrations::sources::device_flow::DeviceFlows;
pub use messaging::Messaging;
pub use models::outside::Outside;
pub use storage::Files;
pub use vault::logins::Logins;
