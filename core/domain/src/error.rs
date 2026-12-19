//! Typed domain errors. The C ABI facade turns each kind into a typed error message.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoreError {
    /// An argument broke a rule (out of range, a sample in the playlist, ...).
    InvalidArgument(String),
    /// An id or file the caller asked for does not exist.
    NotFound(String),
    /// The request does not fit the current state (undo during a drag, a second drag, ...).
    InvalidState(String),
    /// Anything else: I/O, ffmpeg, SQLite, a damaged file.
    Internal(String),
    /// An import was cancelled. Never reported as a failure.
    Cancelled,
}

impl CoreError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::InvalidArgument(message.into())
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }

    pub fn state(message: impl Into<String>) -> Self {
        Self::InvalidState(message.into())
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::Internal(message.into())
    }

    pub fn message(&self) -> &str {
        match self {
            Self::InvalidArgument(m) | Self::NotFound(m) | Self::InvalidState(m) | Self::Internal(m) => m,
            Self::Cancelled => "cancelled",
        }
    }
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for CoreError {}

impl From<std::io::Error> for CoreError {
    fn from(e: std::io::Error) -> Self {
        Self::Internal(e.to_string())
    }
}

impl From<rusqlite::Error> for CoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Internal(format!("SQLite: {e}"))
    }
}

pub type Result<T> = std::result::Result<T, CoreError>;
