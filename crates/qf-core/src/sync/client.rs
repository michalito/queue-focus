//! The journal's one writer: it takes the device's changes, says what to
//! send next, and takes in what the server answered.

use super::*;
use crate::{DurabilityWarning, Outcome, SaveError, Store, Task};
use std::{
    fmt, io,
    path::{Path, PathBuf},
};

/// Why the journal did not take a change or a reply. It is as it was.
#[derive(Debug)]
pub enum JournalError {
    /// It cannot be taken as things stand.
    Refused(String),
    /// It could not be saved.
    Unsaved(io::Error),
}

impl JournalError {
    fn refused(message: &str) -> Self {
        JournalError::Refused(message.into())
    }
}

impl fmt::Display for JournalError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JournalError::Refused(message) => f.write_str(message),
            JournalError::Unsaved(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for JournalError {}

impl From<Rejection> for JournalError {
    fn from(reason: Rejection) -> Self {
        JournalError::Refused(reason.to_string())
    }
}

/// The server's time, and this device's when the reply saying it came.
#[derive(Clone, Copy, Debug)]
struct Observation {
    clock: ClockSample,
    server_time: u64,
}

/// The shared timer as the times of day the views count from.
#[derive(Clone, Debug)]
struct TimerView {
    session: Session,
    started: u64,
    paused: Option<u64>,
}

/// The host serializes all access. Networking gets only an immutable request
/// and returns a response later; neither path borrows the engine during I/O.
#[derive(Debug)]
pub struct Client {
    path: PathBuf,
    envelope: Envelope,
    /// Replayed from `envelope`, and only when that changes.
    projection: Projection,
    observation: Option<Observation>,
    online: bool,
    /// What is wrong with the server, where being offline does not say it.
    trouble: Option<String>,
    durability: Option<String>,
    /// Saves that failed, one after the other, since the last that worked.
    failed_saves: u32,
    /// The journal was found short of durable storage when it was opened,
    /// and nobody has been told: no save handed anyone a warning for it.
    open_outage: bool,
    timer: Option<TimerView>,
}

impl Client {
    pub fn open(path: &Path, device: Id) -> io::Result<Self> {
        let unusable = |message: String| io::Error::new(io::ErrorKind::InvalidData, message);
        let envelope: Envelope = read_private(path, MAX_ENVELOPE_BYTES)?;
        envelope.validate().map_err(|e| unusable(e.to_string()))?;
        if device != envelope.device {
            return Err(unusable(
                "credentials belong to another installation".into(),
            ));
        }
        // Re-sync the directory on every open, covering a prior post-rename
        // failure even if the process died before it could retain the warning.
        let durability = sync_parent(path).err().map(|e| e.to_string());
        Ok(Self {
            path: path.into(),
            projection: envelope.projection(),
            envelope,
            observation: None,
            online: false,
            trouble: None,
            open_outage: durability.is_some(),
            durability,
            failed_saves: 0,
            timer: None,
        })
    }

    pub fn envelope(&self) -> &Envelope {
        &self.envelope
    }

    /// The queue as this device shows it, with its unsent edits.
    pub fn projected(&self) -> &Snapshot {
        &self.projection.snapshot
    }

    // ---- the exchange --------------------------------------------------

    /// What to send next: the oldest unconfirmed command, or nothing but the
    /// question what is new. `None` while nothing may be sent.
    pub fn request(&self) -> Option<ExchangeRequest> {
        if self.durability.is_some() || self.envelope.suspension.is_some() {
            return None;
        }
        Some(ExchangeRequest {
            version: PROTOCOL_VERSION,
            checkpoint: Some(self.envelope.confirmed.checkpoint()),
            command: self.envelope.pending.first().cloned(),
        })
    }

    /// The server cannot be reached, or not usefully: `trouble` says what is
    /// wrong when there is more to say than that this device is offline.
    pub fn network_failed(&mut self, trouble: Option<String>) {
        self.online = false;
        self.trouble = trouble;
    }

    /// Take in the server's answer to `request`, which came at `clock`.
    ///
    /// Most answers say that nothing has changed, once every few seconds for
    /// as long as the app runs. Those are not saved: they only tell how the
    /// clocks stand, which the file need not know as long as its own pair
    /// still agrees. The server's time is taken as it comes, even if it has
    /// gone back: whether this is the same queue is for its history to say.
    pub fn accept(
        &mut self,
        request: &ExchangeRequest,
        response: ExchangeResponse,
        clock: ClockSample,
    ) -> Result<Outcome<Option<Settlement>>, JournalError> {
        if self.envelope.quarantined() {
            return Err(JournalError::refused(
                "response arrived after the queue entered recovery",
            ));
        }
        if response.device != self.envelope.device
            || (request.command.is_some()
                && request.command.as_ref() != self.envelope.pending.first())
        {
            return Err(JournalError::refused(
                "sync response does not belong to this queue",
            ));
        }
        let server_time = response.server_time;
        let (snapshot, receipt) = response.verify(request, &self.envelope.confirmed)?;
        let nothing_new = snapshot.is_none() && receipt.is_none();
        let outcome = if nothing_new && self.envelope.clocks_agree(server_time, clock.wall) {
            Outcome::saved(None)
        } else {
            let mut candidate = self.envelope.clone();
            candidate.server_time = server_time;
            candidate.wall_time = clock.wall;
            let settlement = receipt.map(|receipt| candidate.settle(receipt));
            if let Some(snapshot) = snapshot {
                candidate.confirmed = snapshot;
            }
            candidate.assign_handles()?;
            self.install(candidate)?.map(|()| settlement)
        };
        self.observation = Some(Observation { clock, server_time });
        self.online = self.durability.is_none();
        self.trouble = None;
        Ok(outcome)
    }

    /// Stop sending until the user, or with `recovery` a new directory, has
    /// put right what `message` says. That holds from now on, even if it
    /// cannot be saved: this is the one thing the journal knows before its
    /// file does. An engine opened from that file, by a start or after a
    /// panic, asks the server, which checks the queue it names and says so
    /// again.
    pub fn suspend(&mut self, message: &str, recovery: bool) -> Result<Outcome<()>, JournalError> {
        self.network_failed(None);
        let suspension = Some(Suspension {
            // A later auth failure must never downgrade a history quarantine.
            recovery: recovery || self.envelope.quarantined(),
            message: message.chars().take(512).collect(),
        });
        let mut candidate = self.draft();
        candidate.suspension.clone_from(&suspension);
        let result = self.install(candidate);
        self.envelope.suspension = suspension;
        result
    }

    pub fn resume_after_repair(&mut self) -> Result<Outcome<()>, JournalError> {
        if self.envelope.quarantined() {
            return Err(JournalError::refused(
                "history recovery requires a new data directory",
            ));
        }
        let mut candidate = self.draft();
        candidate.suspension = None;
        self.install(candidate)
    }

    // ---- the device's changes ------------------------------------------

    fn can_edit(&self) -> Result<(), JournalError> {
        if self.durability.is_some() {
            return Err(JournalError::refused(
                "sync save is waiting for durable storage",
            ));
        }
        if self.envelope.quarantined() {
            return Err(JournalError::refused(
                "this queue requires recovery; export into a new data directory",
            ));
        }
        if self.envelope.pending.len() >= MAX_PENDING {
            return Err(JournalError::refused(
                "pending queue is full; input has not been saved",
            ));
        }
        Ok(())
    }

    /// Save an edit to the queue, to be sent in its turn. It shows at once.
    pub fn enqueue_queued(&mut self, action: QueuedAction) -> Result<Outcome<Id>, JournalError> {
        self.can_edit()?;
        let command = Command::new(&self.envelope.confirmed, Action::Queued { action });
        let id = command.id;
        let candidate = self.draft_with(command)?;
        let projection = candidate.projection();
        if let Some((_, reason)) = projection.conflicts.iter().find(|(c, _)| *c == id) {
            return Err(reason.clone().into());
        }
        self.install_with(candidate, projection, save_journal)
            .map(|outcome| outcome.map(|()| id))
    }

    /// Save a change to Now, to be sent at once. It shows only once the
    /// server has confirmed it.
    pub fn enqueue_focus(
        &mut self,
        action: FocusAction,
        clock: ClockSample,
    ) -> Result<Outcome<Id>, JournalError> {
        self.can_edit()?;
        let observed = self
            .observation
            .filter(|_| self.focus_ready(clock))
            .ok_or_else(|| {
                JournalError::refused("wait for sync before changing Now or the timer")
            })?;
        // Undo needs the server's private record, so the offer it makes is
        // what a device can check; anything else it can try for itself.
        let undo = match &action {
            FocusAction::Undo { completion } => Some(*completion),
            _ => None,
        };
        let command = Command::new(
            &self.envelope.confirmed,
            Action::Focus {
                guard: FocusGuard::observed(&self.envelope.confirmed, observed.server_time),
                action,
            },
        );
        match undo {
            Some(completion) => {
                if self.status(clock).undo.map(|offer| offer.command) != Some(completion) {
                    return Err(JournalError::refused("completion is no longer undoable"));
                }
            }
            None => ServerState::from_confirmed(&self.envelope.confirmed)
                .apply(&command, self.server_now(clock))?,
        }
        let id = command.id;
        self.install(self.draft_with(command)?)
            .map(|outcome| outcome.map(|()| id))
    }

    /// Explicit dismissal only; never called as part of reconciling a receipt.
    pub fn dismiss_recovery(&mut self, command: Id) -> Result<Outcome<()>, JournalError> {
        if self.envelope.quarantined() {
            return Err(JournalError::refused(
                "preserve this quarantined queue and recover into a new directory",
            ));
        }
        let mut candidate = self.draft();
        candidate.recovery.retain(|r| r.command.id != command);
        candidate.assign_handles()?;
        self.install(candidate)
    }

    // ---- saving --------------------------------------------------------

    /// The journal, to be changed and saved. Polls that brought nothing new
    /// were not saved, so the clocks they told go with whatever is.
    fn draft(&self) -> Envelope {
        let mut draft = self.envelope.clone();
        if let Some(observed) = self.observation {
            draft.server_time = observed.server_time;
            draft.wall_time = observed.clock.wall;
        }
        draft
    }

    fn draft_with(&self, command: Command) -> Result<Envelope, JournalError> {
        if command
            .created_task()
            .is_some_and(|task| self.envelope.handles.contains_key(&task))
        {
            return Err(JournalError::refused("task identity has already been used"));
        }
        let mut draft = self.draft();
        draft.pending.push(command);
        draft.assign_handles()?;
        Ok(draft)
    }

    fn install(&mut self, candidate: Envelope) -> Result<Outcome<()>, JournalError> {
        let projection = candidate.projection();
        self.install_with(candidate, projection, save_journal)
    }

    fn install_with(
        &mut self,
        candidate: Envelope,
        projection: Projection,
        save: impl FnOnce(&Path, &Envelope) -> Result<(), SaveError>,
    ) -> Result<Outcome<()>, JournalError> {
        candidate.validate()?;
        // After a save that failed, the file may lack what this one has.
        if candidate == self.envelope && self.failed_saves == 0 {
            return Ok(Outcome::saved(()));
        }
        let saved = save(&self.path, &candidate);
        self.failed_saves = match saved {
            Err(SaveError::BeforeCommit(_)) => self.failed_saves.saturating_add(1),
            _ => 0,
        };
        let warning = match saved {
            Ok(()) => {
                self.durability = None;
                self.open_outage = false;
                None
            }
            // An outage is handed out once, by the save it begins with, or,
            // found at open and told to nobody yet, by the first save in it.
            // A save made during one already told, as by a reply that was on
            // its way when it began, says nothing new.
            Err(SaveError::AfterCommit(error)) => {
                let news = self.durability.is_none() || self.open_outage;
                self.durability = Some(error.to_string());
                self.open_outage = false;
                news.then(|| DurabilityWarning::new(self.path.clone(), error.to_string()))
            }
            Err(SaveError::BeforeCommit(error)) => return Err(JournalError::Unsaved(error)),
        };
        self.projection = projection;
        self.envelope = candidate;
        Ok(Outcome { value: (), warning })
    }

    /// How many saves have failed in a row. While any has it is one outage,
    /// told by whoever met it first, until a save works: a reply's, or that
    /// of a change made here. A reply with nothing to save says nothing
    /// about it.
    pub fn failed_saves(&self) -> u32 {
        self.failed_saves
    }

    pub fn retry_durability(&mut self) -> io::Result<()> {
        sync_parent(&self.path)?;
        self.durability = None;
        self.open_outage = false;
        Ok(())
    }

    /// Whether the journal was found short of durable storage when it was
    /// opened and nobody has been told yet; asking tells.
    pub fn take_open_outage(&mut self) -> bool {
        std::mem::take(&mut self.open_outage)
    }

    // ---- what the views read -------------------------------------------

    fn fresh(&self, clock: ClockSample) -> bool {
        self.online
            && self.durability.is_none()
            && self.envelope.suspension.is_none()
            && self.observation.is_some_and(|o| {
                clock
                    .boot
                    .checked_sub(o.clock.boot)
                    .is_some_and(|n| n <= FRESH_SECS * 1_000_000_000)
            })
    }

    /// A change to Now needs a fresh view of the server and nothing else
    /// waiting to be sent, so the server checks it against the queue the
    /// user saw. The status tells the views the same.
    fn focus_ready(&self, clock: ClockSample) -> bool {
        self.fresh(clock) && self.envelope.pending.is_empty()
    }

    pub fn server_now(&self, clock: ClockSample) -> u64 {
        match self.observation {
            Some(o) => o
                .server_time
                .saturating_add(clock.seconds_since(o.clock).unwrap_or(0)),
            None => self
                .envelope
                .server_time
                .saturating_add(clock.wall.saturating_sub(self.envelope.wall_time)),
        }
    }

    pub fn status(&self, clock: ClockSample) -> SyncStatus {
        let (state, message) = if let Some(message) = &self.durability {
            (ConnectionState::Durability, Some(message.clone()))
        } else if let Some(suspension) = &self.envelope.suspension {
            (
                if suspension.recovery {
                    ConnectionState::Recovery
                } else {
                    ConnectionState::NeedsAttention
                },
                Some(suspension.message.clone()),
            )
        } else if self.fresh(clock) {
            (ConnectionState::Online, None)
        } else {
            (ConnectionState::Offline, self.trouble.clone())
        };
        let focus_available = self.focus_ready(clock);
        let undo = self
            .envelope
            .confirmed
            .undo
            .as_ref()
            .filter(|hint| focus_available && hint.until > self.server_now(clock))
            .and_then(|hint| {
                Some(ClientUndo {
                    command: hint.command,
                    task: self.envelope.handle(hint.task)?,
                    title: hint.title.clone(),
                    remaining: hint.until - self.server_now(clock),
                })
            });
        let pending = self.envelope.pending.len();
        let focus_command = self
            .envelope
            .pending
            .iter()
            .find(|c| c.is_focus())
            .map(|c| c.id);
        let recovery_items = self.envelope.recovery.len();
        SyncStatus {
            summary: status::summary(
                state,
                message.as_deref(),
                focus_command,
                pending,
                recovery_items,
            ),
            state,
            message,
            focus_available,
            pending,
            focus_command,
            likely_conflicts: self.projection.conflicts.len(),
            recovery_items,
            undo,
            last_focus_settlement: self.envelope.last_focus_settlement.clone(),
        }
    }

    /// Constructs the legacy view directly, avoiding normalization's wall
    /// clock mutations. Stable anchors prevent a poll from counting as an edit.
    pub fn store(&mut self, clock: ClockSample) -> Store {
        let server_now = self.server_now(clock);
        let snapshot = &self.projection.snapshot;
        self.timer = snapshot.focus.session.as_ref().map(|session| {
            let elapsed = session.elapsed_at(server_now);
            let shown = |timer: &TimerView| {
                timer
                    .paused
                    .unwrap_or(clock.wall)
                    .saturating_sub(timer.started)
            };
            self.timer
                .take()
                .filter(|timer| timer.session == *session && shown(timer).abs_diff(elapsed) <= 1)
                .unwrap_or_else(|| TimerView {
                    session: session.clone(),
                    started: clock.wall.saturating_sub(elapsed),
                    paused: (!session.running).then_some(clock.wall),
                })
        });
        let timer_of = |task: Id| self.timer.as_ref().filter(|t| t.session.task == task);
        Store {
            next_id: self.envelope.next_handle,
            tasks: snapshot
                .tasks
                .iter()
                .map(|task| Task {
                    id: self
                        .envelope
                        .handle(task.id)
                        .expect("validated task handle"),
                    title: task.title.clone(),
                    bucket: task.bucket,
                    tag: task.tag,
                    created_at: task.created_at,
                    started_at: timer_of(task.id).map(|t| t.started),
                    paused_at: timer_of(task.id).and_then(|t| t.paused),
                })
                .collect(),
        }
    }
}

fn save_journal(path: &Path, envelope: &Envelope) -> Result<(), SaveError> {
    save_private(path, envelope, MAX_ENVELOPE_BYTES)
}

#[cfg(test)]
mod tests;
