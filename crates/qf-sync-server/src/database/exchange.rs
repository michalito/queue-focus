//! What devices ask of the queue: what is new, and to run a command.

use super::devices::authenticate;
use super::{integer, is_newest, json, read_dataset, read_time, save_time, verify_checkpoint};
use super::{Caller, Database, Now};
use crate::Error;
use qf_core::sync::*;
use rusqlite::{params, OptionalExtension, TransactionBehavior};

/// The clock is saved with every command. While devices only ask what is
/// new, which they do every few seconds, this often is enough for one that
/// can take a time a little before the last it was told.
const CLOCK_SAVE_SECS: u64 = 60;

impl Database {
    /// Answer one device's request. `now` reads the machine's clocks; that is
    /// done once it is this request's turn on the file.
    pub fn exchange(
        &mut self,
        caller: &Caller,
        request: &ExchangeRequest,
        now: impl Now,
    ) -> Result<ExchangeResponse, Error> {
        request.validate().map_err(Error::Protocol)?;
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
        let hash = command.fingerprint().map_err(Error::Protocol)?;
        let prior: Option<(String, String, String)> = tx
            .query_row(
                "SELECT device,fingerprint,outcome FROM receipts WHERE command=?1",
                [command.id.to_string()],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let outcome = if let Some((owner, fingerprint, outcome)) = prior {
            if !valid_hash(&fingerprint) {
                return Err(Error::damaged("receipt"));
            }
            if owner != caller.device.to_string() || hash != fingerprint {
                return Err(Error::ReceiptMismatch);
            }
            match serde_json::from_str(&outcome) {
                Ok(ReceiptOutcome::Applied { revision }) if revision > state.snapshot.revision => {
                    return Err(Error::damaged("receipt"))
                }
                outcome => outcome.map_err(|_| Error::damaged("receipt"))?,
            }
        } else {
            let outcome = match state.apply(command, server_time) {
                Ok(()) => {
                    tx.execute(
                        "INSERT INTO history VALUES (?1,?2)",
                        params![integer(state.snapshot.revision)?, state.snapshot.history],
                    )?;
                    tx.execute("UPDATE dataset SET state=?1 WHERE id=1", [json(&state)?])?;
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
                    json(&outcome)?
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
    /// queue, and writes nothing but the time, once a minute.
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
        let mut clock = self.clock;
        let server_time = clock.time(last_time, now()?);
        let unsaved = server_time - self.saved;
        if unsaved >= CLOCK_SAVE_SECS || (unsaved > 0 && !caller.takes_unchanged) {
            save_time(&self.connection, server_time)?;
            self.saved = server_time;
        }
        self.clock = clock;
        self.told = server_time;
        Ok(ExchangeResponse {
            version: PROTOCOL_VERSION,
            device: caller.device,
            server_time,
            snapshot,
            receipt: None,
        })
    }
}
