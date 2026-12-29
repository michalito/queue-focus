//! Copies of the queue to keep, and going on from one.

use super::{integer, json, parent, read_dataset, sqlite_path, Database};
use crate::Error;
use qf_core::sync::Id;
use rusqlite::{params, Connection, OpenFlags, TransactionBehavior};
use std::fs::{self, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::Duration;

impl Database {
    /// Produces a consistent, standalone DB artifact. Never copy a live WAL DB.
    pub fn backup(&self, destination: &Path) -> Result<(), Error> {
        let temporary = parent(destination).join(format!(".backup-{}.tmp", Id::new_v4()));
        let result = (|| {
            let file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(&temporary)?;
            let mut target = Connection::open_with_flags(
                sqlite_path(&temporary)?,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?;
            let backup = rusqlite::backup::Backup::new(&self.connection, &mut target)?;
            backup.run_to_completion(64, Duration::from_millis(10), None)?;
            drop(backup);
            target.close().map_err(|(_, e)| Error::from(e))?;
            file.sync_all()?;
            // Atomic publication without replacing an existing backup.
            fs::hard_link(&temporary, destination)?;
            fs::File::open(parent(destination))?.sync_all()?;
            Ok(())
        })();
        let _ = fs::remove_file(&temporary);
        result
    }

    /// Run against a *copy* of a backup, while the service is stopped.
    /// Establish a new history root; keep used IDs, devices and receipts so
    /// recovering clients cannot accidentally reuse identities.
    pub fn restore_generation(&mut self) -> Result<(), Error> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (mut state, _) = read_dataset(&tx)?;
        state
            .reset_generation(Id::new_v4())
            .map_err(|refused| Error::Invalid(refused.to_string()))?;
        tx.execute("DELETE FROM history", [])?;
        tx.execute(
            "INSERT INTO history VALUES (?1,?2)",
            params![integer(state.snapshot.revision)?, state.snapshot.history],
        )?;
        tx.execute("UPDATE dataset SET state=?1 WHERE id=1", [json(&state)?])?;
        tx.commit()?;
        self.generation = state.snapshot.generation;
        Ok(())
    }
}
