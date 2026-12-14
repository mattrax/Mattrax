//! The crate's error type.

use std::error::Error as StdError;
use std::fmt;
use std::io;
use std::path::PathBuf;

/// Anything that can go wrong reading, parsing or resolving a config.
#[derive(Debug)]
pub enum Error {
    /// The document is not valid YAML or does not match the schema.
    ///
    /// The message already carries the dotted field path and line/column, e.g.
    /// `org.support.email: invalid type: map, expected a string at line 4`.
    Parse(serde_norway::Error),
    /// A file the config depends on could not be read.
    Read {
        /// The path that was opened, as resolved on disk.
        path: PathBuf,
        source: io::Error,
    },
    /// A path in the config exists but is not a regular file.
    NotAFile {
        /// The path that was checked.
        path: PathBuf,
    },
    /// A secret store does not have the requested secret.
    MissingSecret {
        /// The name the reference asked the store for.
        name: String,
    },
    /// A field could not be resolved; the source says why.
    Field {
        /// Dotted path to the field, e.g. `org.logo`.
        field: &'static str,
        source: Box<Error>,
    },
}

impl Error {
    /// Attach the config field a resolution error came from.
    pub(crate) fn field(field: &'static str, source: Error) -> Self {
        Self::Field {
            field,
            source: Box::new(source),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(source) => write!(f, "{source}"),
            Self::Read { path, source } => {
                write!(f, "could not read '{}': {source}", path.display())
            }
            Self::NotAFile { path } => write!(f, "'{}' is not a regular file", path.display()),
            Self::MissingSecret { name } => write!(f, "secret '{name}' is not available"),
            Self::Field { field, source } => write!(f, "{field}: {source}"),
        }
    }
}

impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Parse(source) => Some(source),
            Self::Read { source, .. } => Some(source),
            Self::Field { source, .. } => Some(source),
            Self::NotAFile { .. } | Self::MissingSecret { .. } => None,
        }
    }
}
