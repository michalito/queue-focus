//! One user's authoritative queue. All domain writes, receipts and history
//! fingerprints commit in the same FULL-synchronous SQLite transaction.
mod clock;
mod database;
mod error;
mod http;

pub use database::{Caller, Database, Device, Enrollment};
pub use error::Error;
pub use http::serve;

#[cfg(test)]
mod tests;
