//! What went wrong, in the board's own terms. Only `http` turns one into a response.

/// What kind of failure an error is; `http` gives each its status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    BadRequest,
    Unauthenticated,
    Forbidden,
    NotFound,
    Conflict,
    Invalid,
    TooManyAttempts,
    Internal,
}

/// Every error the board returns; the API shows it as `{ "error", "message", "details" }`
/// (docs/api.md).
#[derive(Debug)]
pub struct AppError {
    pub kind: ErrorKind,
    pub code: &'static str,
    pub message: String,
    pub details: Vec<String>,
    /// What went wrong inside, for the log; never sent to the caller. Logged when the
    /// response is sent, so building an error that is never returned logs nothing.
    pub cause: Option<String>,
    /// Seconds to send as `Retry-After`.
    pub retry_after: Option<i64>,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    fn new(kind: ErrorKind, code: &'static str, message: impl Into<String>) -> AppError {
        AppError {
            kind,
            code,
            message: message.into(),
            details: Vec::new(),
            cause: None,
            retry_after: None,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> AppError {
        AppError::new(ErrorKind::BadRequest, "bad_request", message)
    }

    pub fn unauthenticated() -> AppError {
        AppError::new(
            ErrorKind::Unauthenticated,
            "unauthenticated",
            "sign in first",
        )
    }

    pub fn forbidden(message: impl Into<String>) -> AppError {
        AppError::new(ErrorKind::Forbidden, "forbidden", message)
    }

    pub fn not_found(message: impl Into<String>) -> AppError {
        AppError::new(ErrorKind::NotFound, "not_found", message)
    }

    pub fn conflict(message: impl Into<String>) -> AppError {
        AppError::new(ErrorKind::Conflict, "conflict", message)
    }

    /// A sensitive change needs a second factor proved recently; `code` in the body will do.
    pub fn factor_required() -> AppError {
        AppError::new(
            ErrorKind::Forbidden,
            "factor_required",
            "enter a code from your authenticator or a recovery code",
        )
    }

    /// This org requires a second factor of staff, and the caller has none yet.
    pub fn enrol_first() -> AppError {
        AppError::new(
            ErrorKind::Forbidden,
            "enrol_required",
            "set up a second factor before using the board",
        )
    }

    /// A terminal's device session asked for what only a person at the app may do.
    pub fn device_cannot() -> AppError {
        AppError::new(
            ErrorKind::Forbidden,
            "device_cannot",
            "a terminal's device sign-in cannot do this: use the app, or `thrumctl login --password`",
        )
    }

    /// A device grant nobody has decided yet: ask again after the interval (RFC 8628).
    pub fn authorization_pending() -> AppError {
        AppError::new(
            ErrorKind::BadRequest,
            "authorization_pending",
            "waiting for the request to be approved in the app",
        )
    }

    /// A device grant asked about before its interval passed: wait longer between asks.
    pub fn slow_down() -> AppError {
        AppError::new(
            ErrorKind::BadRequest,
            "slow_down",
            "asked too soon; wait longer between asks",
        )
    }

    /// A device grant its person refused in the app.
    pub fn access_denied() -> AppError {
        AppError::new(
            ErrorKind::Forbidden,
            "access_denied",
            "the request was denied in the app",
        )
    }

    /// An OAuth endpoint's refusal, with RFC 6749's code (`invalid_grant`, `invalid_request`…).
    pub fn oauth(code: &'static str, message: impl Into<String>) -> AppError {
        AppError::new(ErrorKind::BadRequest, code, message)
    }

    /// Too many failed tries; `retry_after` is `None` when only an administrator can help.
    pub fn too_many_attempts(retry_after: Option<i64>) -> AppError {
        let mut e = AppError::new(
            ErrorKind::TooManyAttempts,
            "too_many_attempts",
            "too many attempts; wait before trying again",
        );
        e.retry_after = retry_after;
        e
    }

    pub fn invalid(message: impl Into<String>, details: Vec<String>) -> AppError {
        let mut e = AppError::new(ErrorKind::Invalid, "invalid", message);
        e.details = details;
        e
    }

    pub fn internal(err: impl std::fmt::Display) -> AppError {
        let mut e = AppError::new(
            ErrorKind::Internal,
            "internal",
            "something went wrong on the server",
        );
        e.cause = Some(err.to_string());
        e
    }
}

impl From<sqlx::Error> for AppError {
    fn from(err: sqlx::Error) -> AppError {
        if let sqlx::Error::Database(db) = &err {
            if db.is_unique_violation() {
                return AppError::conflict("that already exists");
            }
            if db.is_check_violation() {
                return AppError::invalid("refused by a rule of the database", Vec::new());
            }
        }
        AppError::internal(err)
    }
}

impl From<thrum_lifecycle::MoveError> for AppError {
    fn from(err: thrum_lifecycle::MoveError) -> AppError {
        use thrum_lifecycle::MoveError::*;
        match err {
            NotPermitted { .. } | MayNotFile(_) => AppError::forbidden(err.to_string()),
            NoSuchMove { .. } | ReasonRequired { .. } => {
                AppError::invalid(err.to_string(), Vec::new())
            }
            RequirementNotMet { .. } => AppError::conflict(err.to_string()),
        }
    }
}
