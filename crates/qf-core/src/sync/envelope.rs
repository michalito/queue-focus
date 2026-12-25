//! The journal file: what a device last confirmed with the server, and what
//! it has still to send. `Client` is the only writer while an app runs.

use super::protocol::invalid;
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const STATE_FILE: &str = "sync-state.json";

/// How far the saved pair of clocks may be out before a poll saves it again.
/// Both are whole seconds and the reply takes a moment to arrive, so clocks
/// that agree still differ by up to two from one poll to the next.
const CLOCK_SLACK_SECS: i128 = 2;

/// A change the server refused, kept until the user puts it away.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryItem {
    pub command: Command,
    pub reason: Rejection,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suspension {
    /// Recovery is irreversible in this directory. Export into a new one.
    pub recovery: bool,
    pub message: String,
}

/// What a command sent to the server came to.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settlement {
    pub command: Id,
    pub outcome: ReceiptOutcome,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub version: u32,
    pub device: Id,
    pub confirmed: Snapshot,
    /// The server's clock and this device's, read together. A start without
    /// the server works the time out from the two, so they are saved with
    /// each change and otherwise only when they stop agreeing.
    pub server_time: u64,
    pub wall_time: u64,
    pub pending: Vec<Command>,
    /// The small numbers the apps know the tasks by. One is never given
    /// twice: `next_handle` only goes up.
    pub handles: BTreeMap<Id, u64>,
    pub next_handle: u64,
    pub recovery: Vec<RecoveryItem>,
    pub suspension: Option<Suspension>,
    #[serde(default)]
    pub last_focus_settlement: Option<Settlement>,
}

impl Envelope {
    pub fn new(
        device: Id,
        confirmed: Snapshot,
        server_time: u64,
        wall_time: u64,
    ) -> Result<Self, Rejection> {
        let mut value = Self {
            version: PROTOCOL_VERSION,
            device,
            confirmed,
            server_time,
            wall_time,
            pending: vec![],
            handles: BTreeMap::new(),
            next_handle: 1,
            recovery: vec![],
            suspension: None,
            last_focus_settlement: None,
        };
        value.assign_handles()?;
        value.validate()?;
        Ok(value)
    }

    /// Whether the journal can be used as it stands. Its size is not looked
    /// at here: reading and saving the file each hold it to the limit.
    pub fn validate(&self) -> Result<(), Rejection> {
        if self.version != PROTOCOL_VERSION || self.device.is_nil() || !self.confirmed.initialized {
            return Err(invalid("invalid sync envelope identity or version"));
        }
        self.confirmed.validate()?;
        if self
            .confirmed
            .focus
            .session
            .as_ref()
            .is_some_and(|s| s.anchor > self.server_time)
        {
            return Err(invalid("timer anchor exceeds the observed server clock"));
        }
        if let Some(settlement) = &self.last_focus_settlement {
            if settlement.command.is_nil()
                || self.pending.iter().any(|c| c.id == settlement.command)
                || matches!(settlement.outcome, ReceiptOutcome::Applied { revision }
                    if revision == 0 || revision > self.confirmed.revision)
            {
                return Err(invalid("invalid persisted focus settlement"));
            }
        }
        if self.pending.len() > MAX_PENDING {
            return Err(invalid("too many pending commands"));
        }
        let mut ids = BTreeSet::new();
        for command in self
            .pending
            .iter()
            .chain(self.recovery.iter().map(|r| &r.command))
        {
            command.validate_syntax()?;
            if command.dataset != self.confirmed.dataset
                || command.generation != self.confirmed.generation
                || !ids.insert(command.id)
                || matches!(command.action, Action::Initialize { .. })
            {
                return Err(invalid("invalid persisted command identity"));
            }
        }
        if self.pending.iter().filter(|c| c.is_focus()).count() > 1 {
            return Err(invalid("multiple pending focus commands"));
        }
        let handles: BTreeSet<_> = self.handles.values().copied().collect();
        if self.next_handle == 0
            || handles.len() != self.handles.len()
            || self
                .handles
                .iter()
                .any(|(id, h)| id.is_nil() || *h == 0 || *h >= self.next_handle)
        {
            return Err(invalid("invalid stable task handles"));
        }
        if self
            .named_tasks()
            .iter()
            .any(|id| !self.handles.contains_key(id))
        {
            return Err(invalid("missing stable task handle"));
        }
        if self
            .suspension
            .as_ref()
            .is_some_and(|s| s.message.chars().count() > 512)
        {
            return Err(invalid("oversized suspension message"));
        }
        Ok(())
    }

    /// The tasks an app can meet: the live ones, the one an undo would bring
    /// back, and those a command here creates.
    fn named_tasks(&self) -> BTreeSet<Id> {
        self.confirmed
            .tasks
            .iter()
            .map(|t| t.id)
            .chain(self.confirmed.undo.iter().map(|u| u.task))
            .chain(self.pending.iter().filter_map(Command::created_task))
            .chain(
                self.recovery
                    .iter()
                    .filter_map(|r| r.command.created_task()),
            )
            .collect()
    }

    /// Give each task without a handle the next one, and forget those of
    /// tasks that are gone for good: a completed task can only come back
    /// while the snapshot still offers to undo it.
    pub fn assign_handles(&mut self) -> Result<(), Rejection> {
        let named = self.named_tasks();
        self.handles.retain(|id, _| named.contains(id));
        for id in named {
            if !self.handles.contains_key(&id) {
                let next = self
                    .next_handle
                    .checked_add(1)
                    .ok_or_else(|| invalid("task handle limit reached"))?;
                self.handles.insert(id, self.next_handle);
                self.next_handle = next;
            }
        }
        Ok(())
    }

    /// Take the first command off the journal, as `receipt` says how it went.
    /// A refused one is kept for the user to review.
    pub(super) fn settle(&mut self, receipt: Receipt) -> Settlement {
        let command = self.pending.remove(0);
        let settlement = Settlement {
            command: receipt.command,
            outcome: receipt.outcome,
        };
        if command.is_focus() {
            self.last_focus_settlement = Some(settlement.clone());
        }
        if let ReceiptOutcome::Rejected { reason } = &settlement.outcome {
            self.recovery.push(RecoveryItem {
                command,
                reason: reason.clone(),
            });
        }
        settlement
    }

    pub fn handle(&self, id: Id) -> Option<u64> {
        self.handles.get(&id).copied()
    }

    pub fn identity(&self, handle: u64) -> Option<Id> {
        self.handles
            .iter()
            .find_map(|(id, h)| (*h == handle).then_some(*id))
    }

    /// The server's history no longer continues this one: the journal is
    /// kept as it is, to be exported.
    pub(super) fn quarantined(&self) -> bool {
        self.suspension.as_ref().is_some_and(|s| s.recovery)
    }

    /// Whether the saved clocks still tell the server's time, now that it is
    /// known to be `server_time` as this device's says `wall_time`.
    pub(super) fn clocks_agree(&self, server_time: u64, wall_time: u64) -> bool {
        let ahead = |server: u64, wall: u64| i128::from(server) - i128::from(wall);
        (ahead(server_time, wall_time) - ahead(self.server_time, self.wall_time)).abs()
            <= CLOCK_SLACK_SECS
    }

    /// The queue as this device shows it. Always replayed over the confirmed
    /// one, never over an earlier projection.
    pub(super) fn projection(&self) -> Projection {
        let mut state = ServerState::from_confirmed(&self.confirmed);
        let mut conflicts = Vec::new();
        let roomy = self.edits_fit_whatever_they_do();
        for command in &self.pending {
            if let Action::Queued { action } = &command.action {
                let result = if roomy {
                    state.replay(command.id, action, self.server_time)
                } else {
                    state.apply(command, self.server_time)
                };
                if let Err(reason) = result {
                    conflicts.push((command.id, reason));
                }
            }
        }
        Projection {
            snapshot: Snapshot {
                revision: self.confirmed.revision,
                history: self.confirmed.history.clone(),
                ..state.snapshot
            },
            conflicts,
        }
    }

    /// Whether no edit here could take the queue past its size, so there is
    /// no need to measure it after each. An edit adds no more than its own
    /// text and the fixed parts of a task. A queue that is nearly full is
    /// measured each time, as the server does: that is slow, but it is the
    /// server's answer, and the limit is some thousands of long titles away.
    fn edits_fit_whatever_they_do(&self) -> bool {
        const FIXED_PARTS: usize = 512;
        fn size(value: &impl Serialize) -> usize {
            serde_json::to_vec(value).map_or(usize::MAX, |bytes| bytes.len())
        }
        self.pending
            .iter()
            .map(|command| size(command).saturating_add(FIXED_PARTS))
            .fold(size(&self.confirmed), usize::saturating_add)
            <= MAX_SNAPSHOT_BYTES
    }
}

/// The confirmed queue with the edits still to be sent replayed over it, in
/// the order they were made.
#[derive(Clone, Debug)]
pub(super) struct Projection {
    /// Its revision and history are the confirmed queue's: only the server
    /// makes new ones.
    pub(super) snapshot: Snapshot,
    /// The edits left out, as they no longer fit the queue: the server will
    /// probably refuse them too, but only its receipt decides.
    pub(super) conflicts: Vec<(Id, Rejection)>,
}
