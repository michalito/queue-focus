//! The file the queue is kept in.

mod backup;
mod devices;
mod exchange;

pub use devices::{Caller, Device, Enrollment};

use crate::clock::{self, ServerClock};
use crate::Error;
use qf_core::sync::*;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

const SCHEMA: i64 = 1;

/// Reads the machine's clocks.
pub trait Now: FnOnce() -> io::Result<ClockSample> {}
impl<F: FnOnce() -> io::Result<ClockSample>> Now for F {}

pub struct Database {
    connection: Connection,
    /// Which queue this is, to tell a device's by without reading it.
    dataset: Id,
    generation: Id,
    clock: ServerClock,
    /// The latest time told to a device.
    told: u64,
    /// The latest time saved, for the next start to go on from.
    saved: u64,
}

impl Database {
    /// Explicit creation only. Starting the HTTP service never creates a DB.
    pub fn create(path: &Path) -> Result<Self, Error> {
        Self::create_at(path, clock::now)
    }
    pub(crate) fn create_at(path: &Path, now: impl Now) -> Result<Self, Error> {
        let clock = ServerClock::start(0, now()?);
        let parent = parent(path);
        if parent.exists() {
            if fs::metadata(parent)?.permissions().mode() & 0o077 != 0 {
                return Err(Error::Invalid(
                    "use a dedicated data directory with mode 0700".into(),
                ));
            }
        } else {
            fs::create_dir_all(parent)?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
        // Closed before SQLite opens it: that would undo SQLite's own locks.
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?
            .sync_all()?;
        let mut connection = open_connection(path)?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE dataset (id INTEGER PRIMARY KEY CHECK(id=1), state TEXT NOT NULL, last_time INTEGER NOT NULL);
             CREATE TABLE history (revision INTEGER PRIMARY KEY, fingerprint TEXT NOT NULL);
             CREATE TABLE devices (id TEXT PRIMARY KEY, label TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE, revoked INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE receipts (command TEXT PRIMARY KEY, device TEXT NOT NULL REFERENCES devices(id), fingerprint TEXT NOT NULL, outcome TEXT NOT NULL);
             PRAGMA user_version=1;"
        )?;
        let state = ServerState::new(Id::new_v4(), Id::new_v4())
            .map_err(|refused| Error::Invalid(refused.to_string()))?;
        tx.execute("INSERT INTO dataset VALUES (1, ?1, 0)", [json(&state)?])?;
        tx.execute(
            "INSERT INTO history VALUES (0, ?1)",
            [&state.snapshot.history],
        )?;
        tx.commit()?;
        fs::File::open(parent)?.sync_all()?;
        Ok(Self {
            connection,
            dataset: state.snapshot.dataset,
            generation: state.snapshot.generation,
            clock,
            told: 0,
            saved: 0,
        })
    }

    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::open_at(path, clock::now)
    }
    pub(crate) fn open_at(path: &Path, now: impl Now) -> Result<Self, Error> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() {
            return Err(Error::Invalid(
                "database must be an existing regular file".into(),
            ));
        }
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        let mut connection = open_connection(path)?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != SCHEMA {
            return Err(Error::Invalid(
                "unsupported database schema; refusing to serve".into(),
            ));
        }
        // In one go: a server can be changing both meanwhile.
        let tx = connection.transaction()?;
        let (state, last_time) = read_dataset(&tx)?;
        if !is_newest(&tx, &state.snapshot.checkpoint())? {
            return Err(Error::damaged("history"));
        }
        tx.finish()?;
        Ok(Self {
            connection,
            dataset: state.snapshot.dataset,
            generation: state.snapshot.generation,
            clock: ServerClock::start(last_time, now()?),
            told: last_time,
            saved: last_time,
        })
    }

    /// Whether the file can be read at all.
    pub fn check(&self) -> Result<(), Error> {
        self.connection
            .query_row("SELECT 1 FROM dataset WHERE id=1", [], |_| Ok(()))?;
        Ok(())
    }
}

/// A server that is stopped goes on from the time it left off. It has little
/// time left itself, so another who has the file is not waited for as usual.
impl Drop for Database {
    fn drop(&mut self) {
        if self.told > self.saved {
            let saved = self
                .connection
                .busy_timeout(Duration::from_secs(1))
                .map_err(Error::from)
                .and_then(|()| save_time(&self.connection, self.told));
            if let Err(problem) = saved {
                eprintln!("qf-sync-server: the clock was not saved: {problem}");
            }
        }
    }
}

/// The only way a running server may have the file open. If it opened the file
/// once more by itself, closing that would drop the locks SQLite has on it, and
/// `hold_alone` would take a queue that is being served.
fn open_connection(path: &Path) -> Result<Connection, Error> {
    let conn = Connection::open_with_flags(
        sqlite_path(path)?,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;",
    )?;
    Ok(conn)
}
// macOS /var and /tmp are directory symlinks. Resolve the directory while
// keeping NOFOLLOW on the final filename (SQLite checks every component).
fn sqlite_path(path: &Path) -> Result<std::path::PathBuf, Error> {
    let filename = path
        .file_name()
        .ok_or_else(|| Error::Invalid("missing database filename".into()))?;
    Ok(fs::canonicalize(parent(path))?.join(filename))
}
/// The queue, and the latest time saved.
fn read_dataset(conn: &Connection) -> Result<(ServerState, u64), Error> {
    let (json, last_time): (String, i64) = conn.query_row(
        "SELECT state, last_time FROM dataset WHERE id=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let state: ServerState = serde_json::from_str(&json).map_err(|_| Error::damaged("queue"))?;
    state.validate().map_err(|_| Error::damaged("queue"))?;
    Ok((state, server_time(last_time)?))
}
/// The latest time saved. A timer the device has may have been started by
/// another server on this file since, and no answer may be before it.
fn read_time(conn: &Connection) -> Result<u64, Error> {
    let last_time = conn.query_row("SELECT last_time FROM dataset WHERE id=1", [], |row| {
        row.get(0)
    })?;
    server_time(last_time)
}
fn server_time(saved: i64) -> Result<u64, Error> {
    u64::try_from(saved).map_err(|_| Error::damaged("time"))
}
/// Time is only ever moved on.
fn save_time(conn: &Connection, time: u64) -> Result<(), Error> {
    conn.execute(
        "UPDATE dataset SET last_time=?1 WHERE id=1 AND last_time<?1",
        [integer(time)?],
    )?;
    Ok(())
}
/// Whether this checkpoint is of the newest revision.
fn is_newest(conn: &Connection, checkpoint: &Checkpoint) -> Result<bool, Error> {
    let (revision, fingerprint): (i64, String) = conn.query_row(
        "SELECT revision, fingerprint FROM history ORDER BY revision DESC LIMIT 1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(u64::try_from(revision) == Ok(checkpoint.revision) && checkpoint.history == fingerprint)
}
/// Refuse a device whose queue is not an earlier state of this one.
fn verify_checkpoint(
    conn: &Connection,
    state: &ServerState,
    checkpoint: &Checkpoint,
) -> Result<(), Error> {
    // A revision the file has no room for is not in it either.
    let historical: Option<String> = match i64::try_from(checkpoint.revision) {
        Ok(revision) => conn
            .query_row(
                "SELECT fingerprint FROM history WHERE revision=?1",
                [revision],
                |row| row.get(0),
            )
            .optional()?,
        Err(_) => None,
    };
    let current = &state.snapshot;
    let own = checkpoint.dataset == current.dataset && checkpoint.generation == current.generation;
    match historical.as_deref() {
        // The history has every revision there was, each with its hash.
        Some(hash) if !valid_hash(hash) => Err(Error::damaged("history")),
        None if own && checkpoint.revision <= current.revision => Err(Error::damaged("history")),
        hash => checkpoint.verify(current, hash).map_err(Error::Protocol),
    }
}
fn json(value: &impl Serialize) -> Result<String, Error> {
    serde_json::to_string(value).map_err(|_| Error::Storage("cannot write JSON".into()))
}
fn integer(value: u64) -> Result<i64, Error> {
    i64::try_from(value).map_err(|_| Error::Storage("a number is too large to be saved".into()))
}
fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}
