//! What a database operation can fail with, and what the caller may conclude from it.

use std::fmt;

use rakazo_core::failure::Failure;
use rakazo_core::logging::error_code;

/// Why a statement did not go through. Holds no values from the statement or its rows: Postgres
/// quotes them in a refusal's detail, which is left out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Postgres answered with a refusal.
    Refused {
        /// The SQLSTATE.
        code: String,
        message: String,
        constraint: Option<String>,
    },
    /// The server could not be reached or the connection ended.
    Connection {
        code: Option<&'static str>,
        message: String,
    },
    /// No connection became free in time.
    CheckoutTimeout,
    /// No answer to a statement came in time.
    QueryTimeout,
    /// The transaction outlived its budget and was rolled back.
    TransactionExpired,
    /// A statement of the transaction was refused, so it was rolled back.
    TransactionFailed,
    /// The transaction changed scope and never changed back, so nothing may run in it any more.
    ScopeLeft,
    /// The pool was closed.
    Closed,
    /// The statement and the code around it do not fit together.
    Mismatch(String),
}

/// Postgres codes that say the database cannot take the work right now: read-only during a
/// failover, shutting down or starting up, out of connections, or not reachable.
const UNAVAILABLE: [&str; 10] = [
    "25006", "53300", "57P01", "57P02", "57P03", "08000", "08001", "08003", "08004", "08006",
];
const TOO_MANY_CONNECTIONS: &str = "53300";
/// Serialization failure and deadlock.
const CONFLICTS: [&str; 2] = ["40001", "40P01"];

impl Error {
    /// The SQLSTATE of a refusal.
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Refused { code, .. } => Some(code),
            _ => None,
        }
    }

    fn has_code(&self, wanted: &str) -> bool {
        self.code() == Some(wanted)
    }

    /// Whether the database is unavailable rather than the work wrong, so the caller backs off
    /// and waits instead of failing the work.
    pub fn is_unavailable(&self) -> bool {
        match self {
            Self::Refused { code, message, .. } => {
                UNAVAILABLE.contains(&code.as_str()) || message.contains("read-only transaction")
            }
            Self::Connection { code, .. } => code.is_some(),
            Self::CheckoutTimeout | Self::QueryTimeout => true,
            _ => false,
        }
    }

    pub fn is_too_many_connections(&self) -> bool {
        self.has_code(TOO_MANY_CONNECTIONS)
    }

    /// Whether the same work, started over, can go through: it lost a conflict, or never started.
    pub fn is_conflict(&self) -> bool {
        self.code().is_some_and(|code| CONFLICTS.contains(&code))
    }

    /// A unique constraint rejected the write.
    pub fn is_unique_violation(&self) -> bool {
        self.has_code("23505")
    }

    /// Row security takes no such row from who writes it.
    pub fn is_refused_row(&self) -> bool {
        self.has_code("42501")
    }

    /// A foreign key rejected the write.
    pub fn is_foreign_key_violation(&self) -> bool {
        self.has_code("23503")
    }
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Refused { message, .. }
            | Self::Connection { message, .. }
            | Self::Mismatch(message) => message,
            Self::CheckoutTimeout => "timeout exceeded when trying to connect",
            Self::QueryTimeout => "Query read timeout",
            Self::TransactionExpired => "The transaction took too long and was rolled back",
            Self::TransactionFailed => "The transaction failed and was rolled back",
            Self::ScopeLeft => "The transaction did not return to its own scope",
            Self::Closed => "The database pool is closed",
        };
        formatter.write_str(text)
    }
}

impl std::error::Error for Error {}

impl From<tokio_postgres::Error> for Error {
    fn from(error: tokio_postgres::Error) -> Self {
        if let Some(refusal) = error.as_db_error() {
            return Self::Refused {
                code: refusal.code().code().to_owned(),
                message: refusal.message().to_owned(),
                constraint: refusal.constraint().map(str::to_owned),
            };
        }
        // Everything a peer or the network can cause has a source or says the connection closed.
        // What is left is a value that does not have the type the statement gave it.
        let mut message = error.to_string();
        if let Some(source) = std::error::Error::source(&error) {
            message = format!("{message}: {source}");
        }
        let code = match error_code(&error) {
            "UNKNOWN" if error.is_closed() => Some("ECONNRESET"),
            "UNKNOWN" if message.contains("failed to lookup address") => Some("ENOTFOUND"),
            "UNKNOWN" if message.contains("unexpected end of file") => Some("ECONNRESET"),
            "UNKNOWN" => None,
            code => Some(code),
        };
        if code.is_none() && message.contains("serializing") {
            return Self::Mismatch(message);
        }
        Self::Connection { code, message }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        let code = match &error {
            Error::Refused { code, .. } => Some(code.clone()),
            Error::Connection { code, .. } => code.map(str::to_owned),
            _ => None,
        };
        let failure = Self::new(error.to_string());
        match code {
            Some(code) => failure.with_code(code),
            None => failure,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(code: &str, message: &str) -> Error {
        Error::Refused {
            code: code.into(),
            message: message.into(),
            constraint: None,
        }
    }

    #[test]
    fn tells_an_unavailable_database_from_wrong_work() {
        assert!(refused("57P01", "terminating connection").is_unavailable());
        assert!(
            refused("XX000", "cannot execute UPDATE in a read-only transaction").is_unavailable()
        );
        assert!(Error::CheckoutTimeout.is_unavailable());
        assert!(!refused("23505", "duplicate key").is_unavailable());
        assert!(!refused("28P01", "password authentication failed").is_unavailable());
        assert!(!Error::TransactionExpired.is_unavailable());
    }
}
