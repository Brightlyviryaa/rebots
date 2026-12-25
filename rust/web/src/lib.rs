//! The built web app's server: static files, the API proxy and the computer-screen proxy.
//! A port of `apps/web/server/standalone-server.ts`; `rust/README.md` says how the two are kept
//! in step.

pub mod archive;
pub mod config;
pub mod headers;
pub mod host;
pub mod policy;
pub mod proxy;
pub mod screen;
pub mod server;
pub mod site;
pub mod stack_probe;
pub mod theme;
