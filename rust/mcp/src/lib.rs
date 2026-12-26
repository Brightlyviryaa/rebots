//! A client for Model Context Protocol servers: the tools that people connect. It replaces
//! `@modelcontextprotocol/sdk` and `packages/adapters/src/mcp`.

pub mod address;
pub mod answer;
pub mod apis;
pub mod challenge;
pub mod events;
pub mod failure;
pub mod fetcher;
pub mod header_params;
pub mod message;
pub mod network;
pub mod oauth;
pub mod remote;
pub mod request_mode;
pub mod session;
pub mod settings;
pub mod tools;
pub mod wire;
