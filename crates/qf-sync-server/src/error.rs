use qf_core::sync::Rejection;
use std::fmt;

/// Whose doing it is decides what becomes of a device: it waits for storage
/// to come right, and stops at a refusal until its user acts. So nothing turns
/// into `Protocol` by itself, as the file is checked by the same rules as a
/// request.
#[derive(Debug)]
pub enum Error {
    Unauthorized,
    ReceiptMismatch,
    /// The request is refused.
    Protocol(Rejection),
    /// What the operator asks for cannot be done.
    Invalid(String),
    /// The file cannot be read or written, or what it holds cannot be used.
    /// Written to the log, so it must not quote the queue.
    Storage(String),
}

impl Error {
    /// Something saved is not as this version saves it. What the parser says
    /// is left out: it can quote a title.
    pub(crate) fn damaged(what: &str) -> Self {
        Self::Storage(format!(
            "the saved {what} is damaged, or was saved by a later version"
        ))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized => f.write_str("Device token is missing, invalid or revoked."),
            Self::ReceiptMismatch => {
                f.write_str("Command ID was already used by different content or another device.")
            }
            Self::Protocol(e) => e.fmt(f),
            Self::Invalid(e) | Self::Storage(e) => f.write_str(e),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Storage(match e {
            // By its code: its own message can quote anything.
            rusqlite::Error::SqliteFailure(e, _) => e.to_string(),
            e => e.to_string(),
        })
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Storage(e.to_string())
    }
}
