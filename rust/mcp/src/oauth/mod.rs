//! Signing people in to tool servers with OAuth. Mirrors `packages/adapters/src/mcp/oauth` and the
//! client of `@modelcontextprotocol/sdk` that it uses.

use rakazo_core::failure::Failure;

use crate::failure::causes;

pub mod default_clients;
pub mod discovery;
pub mod endpoint;
pub mod exchange;
pub mod flow;
pub mod issuers;
pub mod material;
pub mod rejection;
pub mod secrets;
pub mod shapes;
pub mod sign_in;

// The names that failures are told apart by.

/// The person has to sign in again.
pub const REAUTHORIZE: &str = "McpReauthorizationRequiredError";
/// What the sign-in holds is no longer the server's.
pub const CREDENTIAL: &str = "McpCredentialRefusedError";
/// The client belongs to another authorization server.
pub const MISMATCH: &str = "McpOAuthServerMismatchError";
/// The sign-in cannot go on as asked, or its server refused it.
pub const REFUSED: &str = "McpOAuthRefusedError";
/// The authorization server could not be reached.
pub const UNAVAILABLE: &str = "McpOAuthUnavailableError";
/// Our own store failed.
pub const STORE: &str = "McpOAuthStoreError";

/// What people are told when they must register a client themselves.
pub const NO_REGISTRATION: &str =
    "Incompatible auth server: does not support dynamic client registration";
const OTHER_SERVER: &str = "MCP OAuth authorization server differs from the one this client was first used with; reconfigure the server's OAuth client";

fn mismatch() -> Failure {
    Failure::named(MISMATCH, OTHER_SERVER)
}

pub fn refused_credential(message: &str) -> Failure {
    Failure::named(CREDENTIAL, message)
}

pub fn refused(message: impl Into<String>) -> Failure {
    Failure::named(REFUSED, message)
}

pub fn reauthorize() -> Failure {
    let message = "MCP authorization expired. Reconnect this server in MCP settings.";
    Failure::named(REAUTHORIZE, message).with_code("MCP_REAUTHORIZATION_REQUIRED")
}

/// Whether what a sign-in holds can never be kept.
pub fn refuses_credential(failure: &Failure) -> bool {
    failure.is(CREDENTIAL) || failure.is(MISMATCH)
}

/// Whether a server only takes clients that people register with it themselves.
pub fn needs_client(failure: &Failure) -> bool {
    causes(failure).any(|failure| failure.message.contains(NO_REGISTRATION))
}
