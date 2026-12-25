//! Runs computers as Docker containers for the API. Ports `infra/sandboxes/supervisor`.

mod actions;
pub mod app;
mod browser;
mod check;
mod computer;
mod control;
mod create;
mod desktop;
pub mod docker;
mod egress;
mod exec;
mod generated;
mod home;
mod lease;
mod networks;
mod readiness;
mod report;
pub mod routes;
mod screens;
pub mod settings;

pub use report::print_egress_report;
