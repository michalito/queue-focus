//! The queue-focus engine for Swift. Every method maps one to one onto
//! `qf_core::Engine`; this crate only converts types and collects problems.
//!
//! `scripts/build-mac-core.sh` builds it as a universal static library and
//! generates the `QfCore` Swift module from it.

mod types;

pub use types::*;

use qf_core::{Engine, EngineError, Outcome, Submitted};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

uniffi::setup_scaffolding!();

/// Problems held for the next `tick` or `flush`. More than this many between
/// two ticks means something is badly wrong, and the first say why.
const MAX_PENDING_PROBLEMS: usize = 16;

/// Why a request did not come back done. Nothing changed in any case.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum QfError {
    /// A file could not be read or a change could not be saved.
    Persistence { message: String },
    /// The arguments could not be used, or named a task that is not there.
    InvalidArgument { message: String },
    /// Not a failure: a change to the shared Now was saved and sent, and the
    /// server decides it. Its settlement names `command_id`. UniFFI has no
    /// generic result to say this in, so it travels as an error, and the app
    /// turns it back into a result of its own at once.
    Pending { command_id: String, message: String },
}

impl fmt::Display for QfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QfError::Persistence { message }
            | QfError::InvalidArgument { message }
            | QfError::Pending { message, .. } => f.write_str(message),
        }
    }
}

impl std::error::Error for QfError {}

impl From<EngineError> for QfError {
    fn from(error: EngineError) -> Self {
        let message = error.to_string();
        match error {
            EngineError::InvalidArgument(_) => QfError::InvalidArgument { message },
            EngineError::Persistence(_) => QfError::Persistence { message },
        }
    }
}

fn invalid(message: String) -> QfError {
    QfError::InvalidArgument { message }
}

/// Told that the sync server has answered.
#[uniffi::export(with_foreign)]
pub trait SyncReplyListener: Send + Sync {
    /// Called on a thread of the engine's own, which waits for it: pass the
    /// word on to the main actor, to call `take_sync_reply` there.
    fn reply_ready(&self);
}

/// The queue, the settings and the reminder, saved to one data directory.
/// Safe to share between threads, though the app keeps every call on the
/// main actor.
#[derive(uniffi::Object)]
pub struct QueueEngine {
    /// Where the files are, to start again from them after a panic.
    dir: PathBuf,
    state: Mutex<State>,
    host: Mutex<qf_sync::Host>,
    open_warning: Option<String>,
}

struct State {
    engine: Engine,
    problems: Vec<String>,
    settlements: Vec<CommandSettlement>,
    /// The engine started again from the files, so a settings problem said
    /// before no longer holds: the next tick says its outage is over.
    settings_outage_over: bool,
    /// Why changes are refused: a panic may have left a change half made in
    /// memory, and the files could not be read to start again.
    damaged: Option<String>,
}

impl State {
    /// After a panic the engine may hold a change half made, so start again
    /// from the files, which hold what last committed. The undo offer and a
    /// settings change not yet written go with it. Until the files can be
    /// read, changes are refused rather than saved on top of a half-made one.
    fn recover(&mut self, dir: &Path, just_panicked: bool) {
        // Settings that cannot be read would come back as the defaults, and
        // the next change would write those over the user's own.
        let reopened = qf_sync::open_engine(dir).and_then(|(engine, warning)| match warning {
            None => Ok(engine),
            Some(warning) => Err(std::io::Error::other(warning)),
        });
        match reopened {
            Ok(engine) => {
                self.engine = engine;
                self.damaged = None;
                // Nothing of the old engine's is waiting to be written now.
                self.settings_outage_over = true;
                self.report(
                    "Queue Focus hit an internal error and reloaded the queue from its files. \
                     The last change may not have been kept."
                        .into(),
                );
            }
            Err(error) => {
                let message = format!(
                    "Queue Focus hit an internal error and cannot reload the queue ({error}), \
                     so it refuses changes until it can."
                );
                if just_panicked {
                    self.report(message.clone());
                }
                self.damaged = Some(message);
            }
        }
    }

    fn usable(&self) -> Result<(), QfError> {
        match &self.damaged {
            Some(message) => Err(QfError::Persistence {
                message: message.clone(),
            }),
            None => Ok(()),
        }
    }

    fn report(&mut self, problem: String) {
        if self.problems.len() < MAX_PENDING_PROBLEMS {
            self.problems.push(problem);
        }
    }

    /// Hand back a change's value; a durability warning waits for the tick.
    fn settle<T>(&mut self, result: Result<Outcome<T>, EngineError>) -> Result<T, QfError> {
        let (value, warning) = result?.into_parts();
        if let Some(warning) = warning {
            self.report(warning.to_string());
        }
        Ok(value)
    }

    /// As `settle`, for a request that may be left with the server.
    fn submit<T>(&mut self, result: Result<Submitted<T>, EngineError>) -> Result<T, QfError> {
        match result? {
            Submitted::Applied(outcome) => self.settle(Ok(outcome)),
            Submitted::Pending(command) => Err(QfError::Pending {
                command_id: command.to_string(),
                message: qf_core::pending_message(command),
            }),
        }
    }
}

impl QueueEngine {
    /// A panic must not lock the app out of its queue, nor leave a half-made
    /// change in memory for the next one to save: a poisoned lock starts
    /// again from the files (see `State::recover`).
    fn lock(&self) -> MutexGuard<'_, State> {
        let (mut state, panicked) = match self.state.lock() {
            Ok(state) => (state, false),
            Err(poisoned) => {
                self.state.clear_poison();
                (poisoned.into_inner(), true)
            }
        };
        if panicked || state.damaged.is_some() {
            state.recover(&self.dir, panicked);
            if state.damaged.is_none() {
                self.host().engine_reopened();
            }
        }
        state
    }

    fn host(&self) -> MutexGuard<'_, qf_sync::Host> {
        self.host.lock().unwrap_or_else(|poisoned| {
            self.host.clear_poison();
            let mut host = poisoned.into_inner();
            host.engine_reopened();
            host
        })
    }

    fn pump(&self, state: &mut State, wake: bool) {
        let mut host = self.host();
        if wake {
            host.wake();
        }
        let update = host.pump(&mut state.engine);
        for warning in update.warnings {
            state.report(warning);
        }
        if let Some(settlement) = update.settlement {
            // Each one counts, as a refusal is told from it, and many can
            // come between two ticks. They wait for the reply being taken,
            // or at the longest for the next tick.
            state.settlements.push(CommandSettlement::from(&settlement));
        }
    }

    fn change<T>(
        &self,
        f: impl FnOnce(&mut Engine) -> Result<Submitted<T>, EngineError>,
    ) -> Result<T, QfError> {
        let mut state = self.lock();
        state.usable()?;
        let result = f(&mut state.engine);
        self.pump(&mut state, true);
        state.submit(result)
    }
}

#[uniffi::export]
impl QueueEngine {
    /// Open the task and settings files in `dir`, creating nothing until the
    /// first change. A task file that cannot be read is an error, so the app
    /// can refuse to start rather than replace it. A settings file that
    /// cannot be read leaves the defaults in place and an `open_warning`.
    #[uniffi::constructor]
    pub fn new(dir: String) -> Result<Arc<Self>, QfError> {
        let dir = PathBuf::from(dir);
        let (host, engine, open_warning) =
            qf_sync::Host::open(&dir).map_err(|e| QfError::Persistence {
                message: e.to_string(),
            })?;
        Ok(Arc::new(QueueEngine {
            dir,
            state: Mutex::new(State {
                engine,
                problems: Vec::new(),
                settlements: Vec::new(),
                settings_outage_over: false,
                damaged: None,
            }),
            host: Mutex::new(host),
            open_warning,
        }))
    }

    /// Why the settings file could not be read at open, if it could not.
    pub fn open_warning(&self) -> Option<String> {
        self.open_warning.clone()
    }

    // ---- reading -------------------------------------------------------

    pub fn snapshot(&self) -> QueueSnapshot {
        let state = self.lock();
        QueueSnapshot::of(
            state.engine.store(),
            state.engine.revision(),
            state.engine.sync_status(),
        )
    }

    pub fn settings(&self) -> QueueSettings {
        QueueSettings::from(self.lock().engine.settings())
    }

    pub fn sync_recovery(&self) -> Vec<SyncRecoveryChange> {
        self.lock()
            .engine
            .sync_recovery()
            .into_iter()
            .map(Into::into)
            .collect()
    }

    pub fn dismiss_sync_recovery(&self, command: String) -> Result<(), QfError> {
        self.change(|e| e.dismiss_sync_recovery(&command).map(Submitted::Applied))
    }

    pub fn retry_sync(&self) -> Result<(), QfError> {
        let mut state = self.lock();
        state.usable()?;
        let result = self.host().retry_sync(&mut state.engine);
        self.pump(&mut state, false);
        state.settle(result)
    }

    pub fn export_sync(&self, destination: String) -> Result<(), QfError> {
        let mut state = self.lock();
        state.usable()?;
        self.pump(&mut state, false);
        self.host()
            .export(&state.engine, Path::new(&destination))
            .map_err(|error| QfError::Persistence {
                message: error.to_string(),
            })
    }

    /// Have `listener` told of each answer from the sync server, so it can be
    /// taken in as it comes rather than on the next tick. The first listener
    /// is kept, for as long as the engine. Without sync it is never called.
    pub fn listen_for_sync_replies(&self, listener: Arc<dyn SyncReplyListener>) {
        self.host().on_reply(move || listener.reply_ready());
    }

    /// Take in the sync server's answer, if one has come, and hand back what
    /// it settled, as a tick does. A problem to tell comes with the next
    /// tick.
    pub fn take_sync_reply(&self) -> Vec<CommandSettlement> {
        let mut state = self.lock();
        if state.damaged.is_none() {
            self.pump(&mut state, false);
        }
        std::mem::take(&mut state.settlements)
    }

    /// Ask the sync server on the next tick rather than when it is next due,
    /// which in an outage can be half a minute away.
    pub fn ask_server_soon(&self) {
        self.host().wake();
    }

    /// When the next flash comes, or why it will not.
    pub fn flash_status(&self, now: u64, local_time: TimeOfDay) -> Result<FlashStatus, QfError> {
        let local_time = local_time.try_into().map_err(invalid)?;
        Ok(self.lock().engine.flash_status(now, local_time).into())
    }

    // ---- the queue -----------------------------------------------------

    /// Parse the add markers and create a task. Without a bucket it goes
    /// where the settings say, or, standalone, to Now while Now is empty; a
    /// marker in the text wins either way. Returns the new task's id.
    pub fn add(&self, text: String, bucket: Option<Bucket>) -> Result<u64, QfError> {
        self.change(|e| e.add(&text, bucket.map(Into::into)))
    }

    /// Delete the current task and pull the head of Next into Now. Returns the
    /// task that was completed, or nothing when Now was empty.
    pub fn complete_current(&self) -> Result<Option<QueueTask>, QfError> {
        let task: Option<qf_core::Task> = self.change(|e| e.complete_current())?;
        Ok(task.as_ref().map(QueueTask::from))
    }

    /// Mark a task done: the current task as by `complete_current`, any
    /// other simply deleted. Either way `undo_complete` can reverse it.
    pub fn complete(&self, id: u64) -> Result<(), QfError> {
        self.change(|e| e.complete(id))
    }

    /// Reverse the most recent completion. `false` when it was not `id`'s or
    /// anything else has changed since.
    pub fn undo_complete(&self, id: u64) -> Result<bool, QfError> {
        self.change(|e| e.undo_complete(id))
    }

    /// Pause or resume the current task's timer. `false` when Now is empty.
    pub fn toggle_pause(&self) -> Result<bool, QfError> {
        self.change(|e| e.toggle_pause())
    }

    /// Make a task current. The one it replaces leads Next.
    pub fn promote(&self, id: u64) -> Result<(), QfError> {
        self.change(|e| e.promote(id))
    }

    /// Delete a task for good; unlike `complete`, it cannot be undone.
    pub fn remove(&self, id: u64) -> Result<(), QfError> {
        self.change(|e| e.remove(id))
    }

    /// Move a task to a zero-based position in a bucket, or to its end
    /// without one. Into Now it is a promotion, whatever the index.
    pub fn move_task(&self, id: u64, bucket: Bucket, index: Option<u32>) -> Result<(), QfError> {
        let index = index.map(|i| i as usize);
        self.change(|e| e.move_to(id, bucket.into(), index))
    }

    /// Drop a task before the row `before` of a bucket, or at its end without
    /// one. `false` when that row has gone or left the bucket since it was
    /// drawn, and nothing moved.
    pub fn move_before(
        &self,
        id: u64,
        bucket: Bucket,
        before: Option<u64>,
    ) -> Result<bool, QfError> {
        self.change(|e| e.move_before(id, bucket.into(), before))
    }

    /// Move a task up (negative) or down within its bucket. `false` when it
    /// is already at that edge.
    pub fn shift(&self, id: u64, delta: i32) -> Result<bool, QfError> {
        self.change(|e| e.shift(id, delta))
    }

    pub fn set_tag(&self, id: u64, tag: Option<TaskTag>) -> Result<(), QfError> {
        self.change(|e| e.set_tag(id, tag.map(Into::into)))
    }

    /// No tag, work, personal, and round again.
    pub fn cycle_tag(&self, id: u64) -> Result<(), QfError> {
        self.change(|e| e.cycle_tag(id))
    }

    /// An empty title is refused and the old one stays.
    pub fn rename(&self, id: u64, title: String) -> Result<(), QfError> {
        self.change(|e| e.rename(id, &title))
    }

    // ---- settings ------------------------------------------------------

    /// Replace the settings. An interval out of range is pulled into range.
    /// Returns whether anything changed; the file catches up on a tick.
    pub fn set_settings(&self, settings: QueueSettings) -> Result<bool, QfError> {
        let settings: qf_core::Settings = settings.try_into().map_err(invalid)?;
        let mut state = self.lock();
        state.usable()?;
        Ok(state.engine.update_settings(|current| *current = settings))
    }

    // ---- the clock -----------------------------------------------------

    /// Call once a second. `now` is the unix time, `local_time` the time of
    /// day the quiet hours read, and `random` any number.
    pub fn tick(
        &self,
        now: u64,
        local_time: TimeOfDay,
        random: u32,
    ) -> Result<TickResult, QfError> {
        let local_time = local_time.try_into().map_err(invalid)?;
        let mut state = self.lock();
        let mut flash = None;
        let mut settings_problem = None;
        let mut settings_outage_ended = std::mem::take(&mut state.settings_outage_over);
        if state.damaged.is_none() {
            self.pump(&mut state, false);
            let tick = state.engine.tick(now, local_time, random);
            settings_problem = tick.settings_problem;
            settings_outage_ended |= tick.settings_outage_ended;
            flash = tick.flash.map(Into::into);
        }
        Ok(TickResult {
            flash,
            problems: std::mem::take(&mut state.problems),
            settings_problem,
            settings_outage_ended,
            settlements: std::mem::take(&mut state.settlements),
        })
    }

    /// A flash now, whatever the quiet rules say, so long as Now holds a
    /// task. The wait for the next one starts over.
    pub fn flash_now(&self, now: u64, random: u32) -> Option<FlashEvent> {
        let mut state = self.lock();
        state.usable().ok()?;
        state.engine.flash_now(now, random).map(Into::into)
    }

    /// Write the settings if the file is behind. Call before the app quits.
    /// Returns every problem not yet reported.
    pub fn flush(&self) -> Vec<String> {
        let mut state = self.lock();
        if state.damaged.is_none() {
            if let Some(problem) = state.engine.flush() {
                state.report(problem);
            }
        }
        std::mem::take(&mut state.problems)
    }

    /// Why the settings are not in their file: a write failed, was
    /// reported, and none has landed since, so quitting now loses changes.
    /// `None` once they are saved, and for an engine that could not start
    /// over, which writes nothing and so cannot be asked to try again.
    pub fn settings_unsaved_problem(&self) -> Option<String> {
        let state = self.lock();
        if state.damaged.is_some() {
            return None;
        }
        state.engine.settings_unsaved_problem().map(str::to_owned)
    }
}

/// Where the data lives: `$XDG_DATA_HOME/queue-focus` when that is set to an
/// absolute path, otherwise `~/Library/Application Support/queue-focus`.
#[uniffi::export]
pub fn default_data_dir() -> String {
    qf_core::data_dir().to_string_lossy().into_owned()
}

/// The menu bar's clock: `"12m"`, `"1h02"`, and `" ⏸"` while paused.
#[uniffi::export]
pub fn short_elapsed(secs: u64, paused: bool) -> String {
    qf_core::short_elapsed(secs, paused)
}

/// The windows' clock: `"00:00"`, `"1:02:05"`.
#[uniffi::export]
pub fn long_elapsed(secs: u64) -> String {
    qf_core::long_elapsed(secs)
}

/// Seconds on a task's clock at `now`, frozen while paused; `None` for a task
/// that is not current.
#[uniffi::export]
pub fn elapsed_secs(task: QueueTask, now: u64) -> Option<u64> {
    qf_core::Task::from(task).elapsed_secs(now)
}

/// Shown in place of the countdown while the reminder holds back.
#[uniffi::export]
pub fn hold_reason_text(reason: HoldReason) -> String {
    qf_core::Hold::from(reason).reason().to_string()
}

#[uniffi::export]
pub fn interval_bounds() -> IntervalBounds {
    IntervalBounds {
        min: qf_core::INTERVAL_MIN,
        max: qf_core::INTERVAL_MAX,
    }
}

/// Titles are cut to this many characters.
#[uniffi::export]
pub fn max_title_chars() -> u32 {
    qf_core::MAX_TITLE_CHARS as u32
}

#[cfg(test)]
mod tests;
