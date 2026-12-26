//! What a failed procedure tells its caller and the log.

use rakazo_contract::issue::{Issue, Segment};
use rakazo_contract::value::Value;
use rakazo_core::client_error::{ClientError, Kind};
use rakazo_core::failure::Failure;
use rakazo_core::logging::{current, enrich};
use rakazo_db::error::Error as DatabaseError;
use rakazo_db::lease::LeaseError;
use rakazo_db::query::Retryable;

use super::Services;

/// Seconds a client waits before it asks again while the database fails over.
pub const RETRY_SECONDS: &str = "5";
const DATABASE_UNAVAILABLE: &str = "db.unavailable";
const BUSY: &str = "Try again in a moment.";
/// Issues of one failed check that are logged.
const LOGGED_ISSUES: usize = 10;

/// An error as the caller reads it.
#[derive(Debug)]
pub struct Refused {
    pub code: &'static str,
    pub status: u16,
    pub message: String,
    pub data: Value,
}

impl Refused {
    pub fn new(code: &'static str, status: u16, message: impl Into<String>) -> Self {
        Self {
            code,
            status,
            message: message.into(),
            data: Value::Undefined,
        }
    }

    fn internal() -> Self {
        Self::new("INTERNAL_SERVER_ERROR", 500, "Internal server error")
    }
}

const MISSING: &str = "Resource not found";

#[derive(Debug)]
pub enum Error {
    /// What the caller named is gone, or not theirs to see.
    Missing,
    /// The same, in words of its own.
    NotFound(&'static str),
    /// The caller can act on it.
    Client(ClientError),
    /// The same, about a service this one asked, and what went wrong there.
    Upstream(Box<(ClientError, Failure)>),
    /// What a transaction read changed under it. It is run again, and when that keeps happening the
    /// caller is told to retry.
    Conflict(&'static str),
    /// Already in the words the caller reads.
    Refused(Box<Refused>),
    Database(DatabaseError),
    /// A handler answered what the contract does not allow.
    Output(Vec<Issue>),
    /// Others are asking a provider about the same accounts, or too many about any.
    Busy,
    /// Anything else. Only the log says what it was.
    Other(Box<Failure>),
    /// What was read shows that the request is still the TypeScript API's to answer. Only a handler
    /// that changed nothing may say so: the request is passed on as it came.
    Elsewhere,
}

impl From<ClientError> for Error {
    fn from(error: ClientError) -> Self {
        Self::Client(error)
    }
}

impl From<Refused> for Error {
    fn from(refused: Refused) -> Self {
        Self::Refused(refused.into())
    }
}

impl From<DatabaseError> for Error {
    fn from(error: DatabaseError) -> Self {
        Self::Database(error)
    }
}

impl From<rakazo_db::RowError> for Error {
    fn from(error: rakazo_db::RowError) -> Self {
        Self::Database(error.into())
    }
}

impl Error {
    pub fn is_unique_violation(&self) -> bool {
        matches!(self, Self::Database(error) if error.is_unique_violation())
    }
}

impl Error {
    /// Whether the caller is told that something else is in the way.
    pub fn is_conflict(&self) -> bool {
        matches!(self, Self::Client(error) if error.kind == Kind::Conflict)
    }
}

impl Retryable for Error {
    fn can_run_again(&self) -> bool {
        match self {
            Self::Database(error) => error.can_run_again(),
            Self::Conflict(_) => true,
            _ => false,
        }
    }
}

impl From<LeaseError> for Error {
    fn from(error: LeaseError) -> Self {
        match error {
            LeaseError::Database(error) => error.into(),
            error => Failure::from(error).into(),
        }
    }
}

impl From<Failure> for Error {
    fn from(failure: Failure) -> Self {
        Self::Other(failure.into())
    }
}

/// Whether a request failed because the database is unavailable. The outage logs it once for every
/// request it fails, and the request's 503 is expected rather than a report.
pub fn is_outage(services: &Services, error: &DatabaseError) -> bool {
    let failed = services.outage.failed(error, "api request");
    if failed {
        enrich("error.expected", true);
        enrich(DATABASE_UNAVAILABLE, true);
    }
    failed
}

/// Whether this request failed on a database outage, so its 503 asks the client to retry soon.
pub fn hit_outage() -> bool {
    current().bindings.contains_key(DATABASE_UNAVAILABLE)
}

impl Error {
    pub fn upstream(error: ClientError, cause: Failure) -> Self {
        Self::Upstream(Box::new((error, cause)))
    }

    /// What went wrong, for the log of work that goes on without it.
    pub fn into_failure(self) -> Failure {
        match self {
            Self::Database(error) => error.into(),
            Self::Other(failure) => *failure,
            Self::Client(error) => Failure::new(error.message).with_code(error.code),
            Self::Upstream(both) => both.1,
            Self::Conflict(message) => Failure::named("TransactionConflictError", message),
            Self::Refused(refused) => Failure::new(refused.message).with_code(refused.code),
            Self::Missing => Failure::named("IsolationError", MISSING),
            Self::NotFound(message) => Failure::named("IsolationError", message),
            Self::Output(_) => Failure::new("Output validation failed"),
            Self::Busy => Failure::named("ProviderTransactionBusyError", BUSY),
            Self::Elsewhere => Failure::new("Not answered here"),
        }
    }

    /// What the caller can act on. An outage they are told to wait out is still reported.
    fn told(
        services: &Services,
        failed: &str,
        error: ClientError,
        cause: Option<Failure>,
    ) -> Refused {
        let status = error.kind.status();
        if status >= 500 && !current().bindings.contains_key("error.expected") {
            let failure = Failure::new(&error.message).with_code(error.code);
            let failure = match cause {
                Some(cause) => failure.caused_by(cause),
                None => failure,
            };
            services
                .log
                .error(failed, &failure.with_status(status), &[]);
        }
        Refused::new(error.code, status, error.message)
    }

    pub(super) fn answer(self, services: &Services, path: &str) -> Refused {
        let log = &services.log;
        let failed = format!("rpc {path} failed");
        match self {
            Self::Refused(refused) => *refused,
            Self::Missing => Self::NotFound(MISSING).answer(services, path),
            Self::NotFound(message) => {
                // Where it was missed is what the log calls it; the stack of a handler says no more.
                let stack = [("error.stack", format!("IsolationError: {message}").into())];
                log.warn(&format!("rpc {path} not found"), &stack);
                Refused::new("NOT_FOUND", 404, message)
            }
            Self::Busy => {
                enrich("error.expected", true);
                log.warn(&format!("rpc {path} provider transaction busy"), &[]);
                Refused::new("SERVICE_UNAVAILABLE", 503, BUSY)
            }
            Self::Client(error) => Self::told(services, &failed, error, None),
            Self::Upstream(both) => Self::told(services, &failed, both.0, Some(both.1)),
            Self::Conflict(message) => {
                let error = ClientError::new(Kind::Conflict, message);
                Self::told(services, &failed, error, None)
            }
            Self::Database(error) if is_outage(services, &error) => {
                Refused::new("SERVICE_UNAVAILABLE", 503, "Service Unavailable")
            }
            error @ (Self::Database(_) | Self::Other(_) | Self::Elsewhere) => {
                log.error(&failed, &error.into_failure(), &[]);
                Refused::internal()
            }
            Self::Output(issues) => {
                // Paths and schema messages only: the refused data can hold message content.
                let issues = issues.iter().take(LOGGED_ISSUES).map(|issue| {
                    let keys = issue.path().map(|segment| match segment {
                        Segment::Key(key) => key.clone(),
                        Segment::Index(index) => index.to_string(),
                    });
                    let keys = keys.collect::<Vec<_>>().join(".");
                    format!("{keys}: {}", issue.message())
                });
                let issues = issues.collect::<Vec<_>>().join("; ");
                let refused =
                    Refused::new("INTERNAL_SERVER_ERROR", 500, "Output validation failed");
                let failure = Failure::new(&refused.message).with_code(refused.code);
                let fields = [("validation.issues", issues.into())];
                log.error(&failed, &failure.with_status(500), &fields);
                refused
            }
        }
    }
}
