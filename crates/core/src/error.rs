//! One error type for the whole application.
//!
//! An [`Error`] says *what kind* of failure happened, so callers can react without
//! reading text, *which message* the reader should see (a localisation key), and *why*
//! it happened, for the log. Cloning is cheap: several waiters can share one failure.
use std::{borrow::Cow, fmt, sync::Arc};

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// The category callers branch on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// The work was no longer wanted. Never shown to the reader.
    Cancelled,
    Timeout,
    /// The remote end answered badly or not at all.
    Network,
    /// Offline mode is on, or there is no connection.
    Offline,
    /// The site wants a person to pass a check in a browser window.
    Challenge,
    RateLimited,
    /// Credentials are missing, expired or refused.
    Auth,
    NotFound,
    /// The source, the format or this machine cannot do it.
    Unsupported,
    /// The request itself makes no sense.
    Invalid,
    /// Stored or received data is damaged.
    Corrupt,
    /// Someone else changed the same thing first.
    Conflict,
    /// Reading or writing a file failed.
    Storage,
    Database,
    Gpu,
    /// A worker process failed or went away.
    Worker,
    /// An extension could not be loaded, before any of its own code ran.
    Load,
    /// An optional component has to be installed first.
    Component,
    Permission,
    /// A signature or a digest does not match.
    Integrity,
    /// A queue is full; low priority work should give up.
    Busy,
    Internal,
}

impl ErrorKind {
    /// The localisation key used when the error carries no more specific one.
    pub const fn message_key(self) -> &'static str {
        match self {
            Self::Cancelled => "error-cancelled",
            Self::Timeout => "error-timeout",
            Self::Network => "error-network",
            Self::Offline => "error-offline",
            Self::Challenge => "error-challenge",
            Self::RateLimited => "error-rate-limited",
            Self::Auth => "error-auth",
            Self::NotFound => "error-not-found",
            Self::Unsupported => "error-unsupported",
            Self::Invalid => "error-invalid",
            Self::Corrupt => "error-corrupt",
            Self::Conflict => "error-conflict",
            Self::Storage => "error-storage",
            Self::Database => "error-database",
            Self::Gpu => "error-gpu",
            Self::Worker => "error-worker",
            Self::Load => "error-load",
            Self::Component => "error-component",
            Self::Permission => "error-permission",
            Self::Integrity => "error-integrity",
            Self::Busy => "error-busy",
            Self::Internal => "error-internal",
        }
    }
    /// Whether trying again later, unchanged, can reasonably succeed.
    pub const fn is_transient(self) -> bool {
        matches!(
            self,
            Self::Timeout
                | Self::Network
                | Self::Offline
                | Self::RateLimited
                | Self::Worker
                | Self::Busy
        )
    }
}

type Cause = Arc<dyn std::error::Error + Send + Sync + 'static>;

#[derive(Debug)]
struct Inner {
    kind: ErrorKind,
    key: Option<&'static str>,
    args: Vec<(&'static str, String)>,
    detail: Cow<'static, str>,
    cause: Option<Cause>,
    trail: Vec<Cow<'static, str>>,
}

#[derive(Clone, Debug)]
pub struct Error(Arc<Inner>);

impl Error {
    pub fn new(kind: ErrorKind, detail: impl Into<Cow<'static, str>>) -> Self {
        Self(Arc::new(Inner {
            kind,
            key: None,
            args: Vec::new(),
            detail: detail.into(),
            cause: None,
            trail: Vec::new(),
        }))
    }
    pub fn from_cause(
        kind: ErrorKind,
        cause: impl std::error::Error + Send + Sync + 'static,
    ) -> Self {
        let detail = cause.to_string();
        Self::new(kind, detail).edit(|inner| inner.cause = Some(Arc::new(cause)))
    }
    pub fn cancelled() -> Self {
        Self::new(ErrorKind::Cancelled, "cancelled")
    }

    fn edit(self, change: impl FnOnce(&mut Inner)) -> Self {
        let mut inner = Arc::try_unwrap(self.0).unwrap_or_else(|shared| Inner {
            kind: shared.kind,
            key: shared.key,
            args: shared.args.clone(),
            detail: shared.detail.clone(),
            cause: shared.cause.clone(),
            trail: shared.trail.clone(),
        });
        change(&mut inner);
        Self(Arc::new(inner))
    }
    /// A specific message for the reader, as a localisation key.
    #[must_use]
    pub fn key(self, key: &'static str) -> Self {
        self.edit(|inner| inner.key = Some(key))
    }
    /// A value the localised message interpolates.
    #[must_use]
    pub fn arg(self, name: &'static str, value: impl ToString) -> Self {
        let value = value.to_string();
        self.edit(|inner| inner.args.push((name, value)))
    }
    /// What was being attempted. The newest note comes first in the report.
    #[must_use]
    pub fn context(self, note: impl Into<Cow<'static, str>>) -> Self {
        let note = note.into();
        self.edit(|inner| inner.trail.push(note))
    }
    #[must_use]
    pub fn with_kind(self, kind: ErrorKind) -> Self {
        self.edit(|inner| inner.kind = kind)
    }

    pub fn kind(&self) -> ErrorKind {
        self.0.kind
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.kind == ErrorKind::Cancelled
    }
    pub fn message_key(&self) -> &'static str {
        self.0.key.unwrap_or(self.0.kind.message_key())
    }
    pub fn args(&self) -> &[(&'static str, String)] {
        &self.0.args
    }
    pub fn detail(&self) -> &str {
        &self.0.detail
    }
    /// The whole story, for the log and the diagnostics panel.
    pub fn report(&self) -> String {
        let mut out = format!("[{:?}] ", self.0.kind);
        for note in self.0.trail.iter().rev() {
            out.push_str(note);
            out.push_str(": ");
        }
        out.push_str(&self.0.detail);
        let mut cause = self
            .0
            .cause
            .as_deref()
            .and_then(|c| std::error::Error::source(c));
        while let Some(next) = cause {
            out.push_str(" · ");
            out.push_str(&next.to_string());
            cause = next.source();
        }
        out
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if f.alternate() {
            return f.write_str(&self.report());
        }
        for note in self.0.trail.iter().rev() {
            write!(f, "{note}: ")?;
        }
        f.write_str(&self.0.detail)
    }
}
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0
            .cause
            .as_deref()
            .map(|c| c as &(dyn std::error::Error + 'static))
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind as Io;
        let kind = match e.kind() {
            Io::NotFound => ErrorKind::NotFound,
            Io::PermissionDenied => ErrorKind::Permission,
            Io::TimedOut => ErrorKind::Timeout,
            Io::UnexpectedEof | Io::InvalidData => ErrorKind::Corrupt,
            _ => ErrorKind::Storage,
        };
        Self::from_cause(kind, e)
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::from_cause(ErrorKind::Corrupt, e)
    }
}
impl From<std::num::TryFromIntError> for Error {
    fn from(e: std::num::TryFromIntError) -> Self {
        Self::from_cause(ErrorKind::Invalid, e)
    }
}
#[cfg(feature = "sqlite")]
impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        use rusqlite::ErrorCode as Code;
        let kind = match &e {
            rusqlite::Error::QueryReturnedNoRows => ErrorKind::NotFound,
            rusqlite::Error::SqliteFailure(f, _) => match f.code {
                Code::DatabaseBusy | Code::DatabaseLocked => ErrorKind::Busy,
                Code::DatabaseCorrupt | Code::NotADatabase => ErrorKind::Corrupt,
                Code::ConstraintViolation => ErrorKind::Conflict,
                Code::DiskFull | Code::SystemIoFailure | Code::CannotOpen | Code::ReadOnly => {
                    ErrorKind::Storage
                }
                Code::OperationInterrupted => ErrorKind::Cancelled,
                _ => ErrorKind::Database,
            },
            _ => ErrorKind::Database,
        };
        Self::from_cause(kind, e)
    }
}

/// Attach a kind and a note to foreign errors and to missing values.
pub trait Context<T> {
    fn or_kind(self, kind: ErrorKind, note: impl Into<Cow<'static, str>>) -> Result<T>;
}
impl<T, E: std::error::Error + Send + Sync + 'static> Context<T> for std::result::Result<T, E> {
    fn or_kind(self, kind: ErrorKind, note: impl Into<Cow<'static, str>>) -> Result<T> {
        self.map_err(|e| Error::from_cause(kind, e).context(note))
    }
}
impl<T> Context<T> for Option<T> {
    fn or_kind(self, kind: ErrorKind, note: impl Into<Cow<'static, str>>) -> Result<T> {
        self.ok_or_else(|| Error::new(kind, note))
    }
}

/// `ensure!(condition, Kind, "format {args}")`
#[macro_export]
macro_rules! ensure {
    ($cond:expr, $kind:ident, $($arg:tt)+) => {
        if !$cond {
            return Err($crate::Error::new($crate::ErrorKind::$kind, format!($($arg)+)));
        }
    };
}
/// `bail!(Kind, "format {args}")`
#[macro_export]
macro_rules! bail {
    ($kind:ident, $($arg:tt)+) => {
        return Err($crate::Error::new($crate::ErrorKind::$kind, format!($($arg)+)))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_kind_message_and_trail() {
        let io = std::io::Error::new(std::io::ErrorKind::PermissionDenied, "denied");
        let e = Error::from(io)
            .key("error-library-folder")
            .arg("path", "D:/Manga")
            .context("scanning");
        let shared = e.clone().context("starting");
        assert_eq!(e.kind(), ErrorKind::Permission);
        assert_eq!(e.message_key(), "error-library-folder");
        assert_eq!(e.args(), [("path", "D:/Manga".to_owned())]);
        assert_eq!(e.to_string(), "scanning: denied");
        assert_eq!(shared.to_string(), "starting: scanning: denied");
        assert!(ErrorKind::Network.is_transient() && !ErrorKind::Integrity.is_transient());
    }
}
