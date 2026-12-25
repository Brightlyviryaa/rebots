//! What went wrong, with the fields a TypeScript `Error` carries to callers and logs.

use std::fmt;

use crate::logging::{UNKNOWN, error_code};

/// A failure callers tell apart by more than its message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Other,
    /// The work was called off by whoever asked for it.
    Aborted,
    /// A service's own kind of failure, named by that service.
    Named(&'static str),
}

#[derive(Clone, Debug)]
pub struct Failure {
    pub kind: Kind,
    pub message: String,
    /// A stable machine code, such as `ECONNRESET`.
    pub code: Option<String>,
    /// The HTTP status of the answer that reported this failure.
    pub status: Option<u16>,
    pub cause: Option<Box<Failure>>,
}

impl Failure {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Other,
            message: message.into(),
            code: None,
            status: None,
            cause: None,
        }
    }

    pub fn named(name: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind: Kind::Named(name),
            ..Self::new(message)
        }
    }

    /// A library's error, with the errors it says caused it.
    pub fn of(error: &(dyn std::error::Error + 'static)) -> Self {
        let failure = Self::new(error.to_string());
        match error.source() {
            Some(cause) => failure.caused_by(Self::of(cause)),
            None => match error_code(error) {
                UNKNOWN => failure,
                code => failure.with_code(code),
            },
        }
    }

    pub fn aborted() -> Self {
        Self {
            kind: Kind::Aborted,
            ..Self::new("This operation was aborted")
        }
    }

    pub fn with_status(mut self, status: u16) -> Self {
        self.status = Some(status);
        self
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
    }

    pub fn caused_by(mut self, cause: Self) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    pub fn is(&self, name: &str) -> bool {
        matches!(self.kind, Kind::Named(own) if own == name)
    }

    /// The name JavaScript gives an error of this kind.
    pub fn name(&self) -> &'static str {
        match self.kind {
            Kind::Aborted => "AbortError",
            _ => "Error",
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for Failure {}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        let code = crate::logging::error_code(&error);
        let failure = Self::new(error.to_string());
        if code == "UNKNOWN" {
            failure
        } else {
            failure.with_code(code)
        }
    }
}

impl From<serde_json::Error> for Failure {
    fn from(error: serde_json::Error) -> Self {
        Self::new(error.to_string())
    }
}
