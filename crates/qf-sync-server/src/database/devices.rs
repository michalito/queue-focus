//! The devices that may use the queue, and the tokens they show.

use super::Database;
use crate::Error;
use qf_core::sync::{fingerprint, Id};
use rusqlite::{params, Connection, OptionalExtension};

/// Do not derive Debug: an enrollment contains a bearer credential.
pub struct Enrollment {
    pub device: Id,
    pub token: String,
}

/// A device as the operator sees it.
pub struct Device {
    pub id: Id,
    pub label: String,
    pub revoked: bool,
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

impl Database {
    pub fn enroll(&mut self, label: &str) -> Result<Enrollment, Error> {
        if label.trim().is_empty()
            || label.chars().count() > 128
            || label.contains(char::is_control)
        {
            return Err(Error::Invalid(
                "device label must be 1–128 characters on one line".into(),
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
                token_hash(&enrollment.token)?
            ],
        )?;
        Ok(enrollment)
    }

    /// Every device there ever was, in the order they were enrolled. One that
    /// is lost took its UUID with it, and can only be told by its label.
    pub fn devices(&self) -> Result<Vec<Device>, Error> {
        let mut devices = self
            .connection
            .prepare("SELECT id, label, revoked FROM devices ORDER BY rowid")?;
        let rows = devices.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?))
        })?;
        rows.map(|row| {
            let (id, label, revoked) = row?;
            let id = id.parse().map_err(|_| Error::damaged("device"))?;
            Ok(Device { id, label, revoked })
        })
        .collect()
    }

    /// Rotation retains the device identity used by all old command receipts.
    /// A device that was revoked is let in again, with the new token.
    pub fn rotate(&mut self, device: Id) -> Result<Enrollment, Error> {
        let enrollment = Enrollment {
            device,
            token: new_token(),
        };
        let changed = self.connection.execute(
            "UPDATE devices SET token_hash=?1, revoked=0 WHERE id=?2",
            params![token_hash(&enrollment.token)?, device.to_string()],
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

    /// Whether a request may be taken in. It is not known by then what it
    /// asks, so `exchange` looks again, together with what it does.
    pub fn authenticate(&self, caller: &Caller) -> Result<(), Error> {
        authenticate(&self.connection, caller)
    }
}

pub(super) fn authenticate(conn: &Connection, caller: &Caller) -> Result<(), Error> {
    if caller.token.len() > 256 {
        return Err(Error::Unauthorized);
    }
    let device: Option<String> = conn
        .query_row(
            "SELECT id FROM devices WHERE token_hash=?1 AND revoked=0",
            [token_hash(&caller.token)?],
            |row| row.get(0),
        )
        .optional()?;
    if device != Some(caller.device.to_string()) {
        return Err(Error::Unauthorized);
    }
    Ok(())
}

/// The hash of the token as JSON, quotes and all: another would shut out
/// every device there is.
fn token_hash(token: &str) -> Result<String, Error> {
    fingerprint(&token).map_err(|_| Error::Storage("cannot hash a token".into()))
}

fn new_token() -> String {
    format!("{}{}", Id::new_v4().simple(), Id::new_v4().simple())
}
