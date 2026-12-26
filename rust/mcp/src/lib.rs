//! A client for Model Context Protocol servers: the tools that people connect. It replaces
//! `@modelcontextprotocol/sdk` and `packages/adapters/src/mcp`.

pub mod address;
pub mod answer;
pub mod apis;
mod asker;
pub mod challenge;
pub mod events;
pub mod failure;
pub mod fetcher;
pub mod header_params;
mod host;
pub mod message;
pub mod network;
pub mod oauth;
mod older;
pub mod remote;
pub mod request_mode;
pub mod session;
pub mod settings;
mod streamable;
pub mod tools;
