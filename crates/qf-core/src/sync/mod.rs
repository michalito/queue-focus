//! Shared queue protocol. Reduction is pure: identity and time are inputs.
//! Transport, receipts and persistence live outside the reducer.

mod client;
mod clock;
mod envelope;
mod persistence;
mod protocol;
mod recovery;
mod reducer;
mod status;

pub use client::{Client, JournalError};
pub use clock::ClockSample;
pub use envelope::{Envelope, RecoveryItem, Settlement, Suspension, STATE_FILE};
pub use persistence::{
    read_private, read_private_bytes, save_private, save_private_bytes, sync_parent, DataLock,
};
pub use protocol::*;
pub use recovery::RecoveryChange;
pub use reducer::ServerState;
pub use status::{ClientUndo, ConnectionState, SyncStatus};
pub use uuid::Uuid as Id;

use envelope::Projection;

#[cfg(test)]
mod tests;
