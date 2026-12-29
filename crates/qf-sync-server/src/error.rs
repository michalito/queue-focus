use qf_core::sync::Rejection;
use std::fmt;

#[derive(Debug)]
pub enum Error {
    Unauthorized,
    ReceiptMismatch,
    Protocol(Rejection),
    Invalid(String),
    Storage(String),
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
        Self::Storage(e.to_string())
    }
}
impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Storage(e.to_string())
    }
}
impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Self::Storage(e.to_string())
    }
}
impl From<Rejection> for Error {
    fn from(e: Rejection) -> Self {
        Self::Protocol(e)
    }
}
