use std::error::Error as StdError;
use std::fmt;

/// What kind of failure an [`Error`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// A unique or primary key constraint rejected the statement.
    UniqueViolation,
    /// MySQL chose this transaction as a deadlock victim or a lock wait timed out.
    Deadlock,
    /// SQLite could not get a lock before the busy timeout.
    Busy,
    /// A statement expected a row and found none.
    RowNotFound,
    /// A value could not be decoded into the requested type.
    Decode,
    /// The connection or its pool is closed.
    Closed,
    /// Any other database, I/O or configuration failure.
    Other,
}

/// An error from the database or from decoding its results.
pub struct Error {
    kind: ErrorKind,
    source: Box<dyn StdError + Send + Sync>,
}

impl Error {
    pub(crate) fn new(kind: ErrorKind, source: impl Into<Box<dyn StdError + Send + Sync>>) -> Self {
        Self {
            kind,
            source: source.into(),
        }
    }

    /// A value could not be decoded; `message` says why.
    pub fn decode(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Decode, message.into())
    }

    pub(crate) fn row_not_found() -> Self {
        Self::new(
            ErrorKind::RowNotFound,
            "no rows returned by a query that expected a row",
        )
    }

    #[cfg(any(feature = "sqlite", feature = "mysql"))]
    pub(crate) fn closed() -> Self {
        Self::new(ErrorKind::Closed, "database connection closed")
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Error")
            .field("kind", &self.kind)
            .field("source", &self.source)
            .finish()
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.source, f)
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        Some(&*self.source)
    }
}
