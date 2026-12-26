use crate::clock::ServerClock;
use qf_core::sync::*;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::time::Duration;

const SCHEMA: i64 = 1;

/// The clock is saved with every command. While devices only ask what is
/// new, which they do every few seconds, this often is enough for one that
/// can take a time a little before the last it was told.
const CLOCK_SAVE_SECS: u64 = 60;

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

/// Do not derive Debug: an enrollment contains a bearer credential.
pub struct Enrollment {
    pub device: Id,
    pub token: String,
}

/// Who a request comes from, as its headers say. Do not derive Debug: it
/// holds the credential.
pub struct Caller {
    pub token: String,
    /// The installation the token must belong to: a token copied to another
    /// machine must not put its work down to the wrong one.
    pub device: Id,
    /// It takes an answer without the queue when there is nothing new, and
    /// one that is told a little before the last. Versions up to 0.7.2 need
    /// the queue every time, and stop for good at a time that went back.
    pub takes_unchanged: bool,
}

/// Reads the machine's clocks: `ClockSample::now`, but in tests.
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
        Self::create_at(path, ClockSample::now)
    }
    pub(crate) fn create_at(path: &Path, now: impl Now) -> Result<Self, Error> {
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
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        file.sync_all()?;
        let mut connection = open_connection(path)?;
        let tx = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "CREATE TABLE dataset (id INTEGER PRIMARY KEY CHECK(id=1), state TEXT NOT NULL, last_time INTEGER NOT NULL);
             CREATE TABLE history (revision INTEGER PRIMARY KEY, fingerprint TEXT NOT NULL);
             CREATE TABLE devices (id TEXT PRIMARY KEY, label TEXT NOT NULL, token_hash TEXT NOT NULL UNIQUE, revoked INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE receipts (command TEXT PRIMARY KEY, device TEXT NOT NULL REFERENCES devices(id), fingerprint TEXT NOT NULL, outcome TEXT NOT NULL);
             PRAGMA user_version=1;"
        )?;
        let state = ServerState::new(Id::new_v4(), Id::new_v4())?;
        tx.execute(
            "INSERT INTO dataset VALUES (1, ?1, 0)",
            [serde_json::to_string(&state)?],
        )?;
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
            clock: ServerClock::start(0, now()?),
            told: 0,
            saved: 0,
        })
    }

    pub fn open(path: &Path) -> Result<Self, Error> {
        Self::open_at(path, ClockSample::now)
    }
    pub(crate) fn open_at(path: &Path, now: impl Now) -> Result<Self, Error> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(Error::Invalid(
                "database must be an existing regular file".into(),
            ));
        }
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        let connection = open_connection(path)?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version != SCHEMA {
            return Err(Error::Invalid(
                "unsupported database schema; refusing to serve".into(),
            ));
        }
        let (state, last_time) = read_dataset(&connection)?;
        verify_checkpoint(&connection, &state, &state.snapshot.checkpoint())?;
        Ok(Self {
            connection,
            dataset: state.snapshot.dataset,
            generation: state.snapshot.generation,
            clock: ServerClock::start(last_time, now()?),
            told: last_time,
            saved: last_time,
        })
    }

    pub fn enroll(&mut self, label: &str) -> Result<Enrollment, Error> {
        if label.trim().is_empty() || label.chars().count() > 128 {
            return Err(Error::Invalid(
                "device label must contain 1–128 characters".into(),
            ));
        }
        let enrollment = Enrollment {
            device: Id::new_v4(),
            token: new_token(),
        };
        self.connection.execute(
            "INSERT INTO devices(id,label,token_hash) VALUES (?1,?2,?3)",
            params![
                enrollment.device.to_string(),
                label,
                fingerprint(&enrollment.token)?
            ],
        )?;
        Ok(enrollment)
    }

    /// Rotation retains the device identity used by all old command receipts.
    pub fn rotate(&mut self, device: Id) -> Result<Enrollment, Error> {
        let enrollment = Enrollment {
            device,
            token: new_token(),
        };
        let changed = self.connection.execute(
            "UPDATE devices SET token_hash=?1, revoked=0 WHERE id=?2",
            params![fingerprint(&enrollment.token)?, device.to_string()],
        )?;
        if changed != 1 {
            return Err(Error::Invalid("unknown device".into()));
        }
        Ok(enrollment)
    }

    pub fn revoke(&mut self, device: Id) -> Result<(), Error> {
        if self.connection.execute(
            "UPDATE devices SET revoked=1 WHERE id=?1",
            [device.to_string()],
        )? != 1
        {
            return Err(Error::Invalid("unknown device".into()));
        }
        Ok(())
    }

    /// Answer one device's request. `now` reads the machine's clocks; that is
    /// done once it is this request's turn on the file.
    pub fn exchange(
        &mut self,
        caller: &Caller,
        request: &ExchangeRequest,
        now: impl Now,
    ) -> Result<ExchangeResponse, Error> {
        request.validate()?;
        match &request.command {
            Some(command) => self.run(caller, request.checkpoint.as_ref(), command, now),
            None => self.fetch(caller, request.checkpoint.as_ref(), now),
        }
    }

    /// Run a command, or find what it came to if it ran before. The change,
    /// its receipt and the clock are saved together or not at all.
    fn run(
        &mut self,
        caller: &Caller,
        checkpoint: Option<&Checkpoint>,
        command: &Command,
        now: impl Now,
    ) -> Result<ExchangeResponse, Error> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        authenticate(&tx, caller)?;
        let (mut state, last_time) = read_dataset(&tx)?;
        let mut clock = self.clock;
        let server_time = clock.time(last_time, now()?);
        if let Some(checkpoint) = checkpoint {
            verify_checkpoint(&tx, &state, checkpoint)?;
        }
        let hash = command.fingerprint()?;
        let prior: Option<(String, String, String)> = tx
            .query_row(
                "SELECT device,fingerprint,outcome FROM receipts WHERE command=?1",
                [command.id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let outcome = if let Some((owner, fingerprint, outcome)) = prior {
            if owner != caller.device.to_string() || hash != fingerprint {
                return Err(Error::ReceiptMismatch);
            }
            serde_json::from_str::<ReceiptOutcome>(&outcome)?
        } else {
            let outcome = match state.apply(command, server_time) {
                Ok(()) => {
                    tx.execute(
                        "INSERT INTO history VALUES (?1,?2)",
                        params![integer(state.snapshot.revision)?, state.snapshot.history],
                    )?;
                    tx.execute(
                        "UPDATE dataset SET state=?1 WHERE id=1",
                        [serde_json::to_string(&state)?],
                    )?;
                    ReceiptOutcome::Applied {
                        revision: state.snapshot.revision,
                    }
                }
                Err(reason) => ReceiptOutcome::Rejected { reason },
            };
            tx.execute(
                "INSERT INTO receipts VALUES (?1,?2,?3,?4)",
                params![
                    command.id.to_string(),
                    caller.device.to_string(),
                    hash,
                    serde_json::to_string(&outcome)?
                ],
            )?;
            outcome
        };
        save_time(&tx, server_time)?;
        tx.commit()?;
        self.clock = clock;
        self.told = server_time;
        self.saved = server_time;
        Ok(ExchangeResponse {
            version: PROTOCOL_VERSION,
            device: caller.device,
            server_time,
            snapshot: Some(state.snapshot),
            receipt: Some(Receipt {
                command: command.id,
                outcome,
            }),
        })
    }

    /// Say what is new since `checkpoint`. Every device asks every few
    /// seconds and there is seldom anything, so that answer does not read the
    /// queue, and writes nothing.
    fn fetch(
        &mut self,
        caller: &Caller,
        checkpoint: Option<&Checkpoint>,
        now: impl Now,
    ) -> Result<ExchangeResponse, Error> {
        let tx = self.connection.transaction()?;
        authenticate(&tx, caller)?;
        let up_to_date = match checkpoint {
            Some(checkpoint) if caller.takes_unchanged => {
                checkpoint.dataset == self.dataset
                    && checkpoint.generation == self.generation
                    && is_newest(&tx, checkpoint)?
            }
            _ => false,
        };
        let (snapshot, last_time) = if up_to_date {
            (None, read_time(&tx)?)
        } else {
            let (state, last_time) = read_dataset(&tx)?;
            if let Some(checkpoint) = checkpoint {
                verify_checkpoint(&tx, &state, checkpoint)?;
            }
            (Some(state.snapshot), last_time)
        };
        tx.finish()?;
        let server_time = self.clock.time(last_time, now()?);
        self.told = server_time;
        let unsaved = self.told - self.saved;
        if unsaved >= CLOCK_SAVE_SECS || (unsaved > 0 && !caller.takes_unchanged) {
            self.save_clock()?;
        }
        Ok(ExchangeResponse {
            version: PROTOCOL_VERSION,
            device: caller.device,
            server_time,
            snapshot,
            receipt: None,
        })
    }

    fn save_clock(&mut self) -> Result<(), Error> {
        save_time(&self.connection, self.told)?;
        self.saved = self.told;
        Ok(())
    }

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
        state.reset_generation(Id::new_v4())?;
        tx.execute("DELETE FROM history", [])?;
        tx.execute(
            "INSERT INTO history VALUES (?1,?2)",
            params![integer(state.snapshot.revision)?, state.snapshot.history],
        )?;
        tx.execute(
            "UPDATE dataset SET state=?1 WHERE id=1",
            [serde_json::to_string(&state)?],
        )?;
        tx.commit()?;
        self.generation = state.snapshot.generation;
        Ok(())
    }

    pub fn healthy(&self) -> bool {
        self.connection
            .query_row("SELECT 1 FROM dataset WHERE id=1", [], |r| {
                r.get::<_, i64>(0)
            })
            .is_ok()
    }
}

/// A server that is stopped goes on from the time it left off.
impl Drop for Database {
    fn drop(&mut self) {
        if self.told > self.saved {
            let _ = self.save_clock();
        }
    }
}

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
fn authenticate(conn: &Connection, caller: &Caller) -> Result<(), Error> {
    if caller.token.len() > 256 {
        return Err(Error::Unauthorized);
    }
    let device: Option<String> = conn
        .query_row(
            "SELECT id FROM devices WHERE token_hash=?1 AND revoked=0",
            [fingerprint(&caller.token)?],
            |row| row.get(0),
        )
        .optional()?;
    if device != Some(caller.device.to_string()) {
        return Err(Error::Unauthorized);
    }
    Ok(())
}
/// The queue, and the latest time saved.
fn read_dataset(conn: &Connection) -> Result<(ServerState, u64), Error> {
    let (json, last_time): (String, i64) = conn.query_row(
        "SELECT state, last_time FROM dataset WHERE id=1",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let state: ServerState = serde_json::from_str(&json)?;
    state.validate()?;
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
    u64::try_from(saved).map_err(|_| Error::Storage("invalid server time".into()))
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
    Ok(integer(checkpoint.revision)? == revision && checkpoint.history == fingerprint)
}
/// Refuse a device whose queue is not an earlier state of this one.
fn verify_checkpoint(
    conn: &Connection,
    state: &ServerState,
    checkpoint: &Checkpoint,
) -> Result<(), Error> {
    let historical: Option<String> = conn
        .query_row(
            "SELECT fingerprint FROM history WHERE revision=?1",
            [integer(checkpoint.revision)?],
            |row| row.get(0),
        )
        .optional()?;
    Ok(checkpoint.verify(&state.snapshot, historical.as_deref())?)
}
fn integer(value: u64) -> Result<i64, Error> {
    i64::try_from(value).map_err(|_| Error::Invalid("integer exceeds database range".into()))
}
fn new_token() -> String {
    format!("{}{}", Id::new_v4().simple(), Id::new_v4().simple())
}
fn parent(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}
