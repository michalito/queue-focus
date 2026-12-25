use crate::{Config, Failure, Transport};
use qf_core::sync::*;
use std::{
    io,
    sync::{
        mpsc::{self, Receiver, SyncSender, TryRecvError},
        Arc, OnceLock,
    },
    thread,
};

const SECOND: u64 = 1_000_000_000;
/// How often a device that is up to date asks what is new.
const POLL_SECS: u64 = 2;

struct WorkResult {
    request: ExchangeRequest,
    result: Result<(ExchangeResponse, ClockSample), Failure>,
}

#[derive(Default)]
pub struct WorkerUpdate {
    pub settlement: Option<Settlement>,
    /// Problems to tell, each once.
    pub warnings: Vec<String>,
}

/// Called on the worker's own thread.
type OnReply = Arc<OnceLock<Box<dyn Fn() + Send + Sync>>>;

/// The thread that exchanges with the server, by its two channels. Dropping
/// them stops it after its bounded in-flight request. Nothing joins it: UI
/// shutdown must not wait on the network.
struct Exchanger {
    requests: SyncSender<ExchangeRequest>,
    replies: Receiver<WorkResult>,
}

impl Exchanger {
    fn start(config: Config, on_reply: OnReply) -> io::Result<Self> {
        let (requests, incoming) = mpsc::sync_channel::<ExchangeRequest>(1);
        let (outgoing, replies) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("queue-focus-sync".into())
            .spawn(move || {
                let transport = Transport::new(config);
                while let Ok(request) = incoming.recv() {
                    let result = match &transport {
                        Ok(transport) => transport.exchange(&request).and_then(|response| {
                            ClockSample::now()
                                .map(|clock| (response, clock))
                                .map_err(|_| Failure::Clock)
                        }),
                        Err(error) => Err(error.clone()),
                    };
                    if outgoing.send(WorkResult { request, result }).is_err() {
                        break;
                    }
                    if let Some(tell) = on_reply.get() {
                        tell();
                    }
                }
            })?;
        Ok(Self { requests, replies })
    }
}

/// How long to wait after each failure in a row. The first is tried again at
/// once, as often it is only the one; then after 1, 2, 4 seconds and so on.
#[derive(Default)]
struct Backoff {
    failures: u32,
}

impl Backoff {
    const LONGEST_SECS: u64 = 30;

    /// Seconds to wait after one more failure.
    fn after_failure(&mut self) -> u64 {
        self.failures = self.failures.saturating_add(1);
        match self.failures {
            1 => 0,
            n => 1u64
                .checked_shl(n - 2)
                .map_or(Self::LONGEST_SECS, |secs| secs.min(Self::LONGEST_SECS)),
        }
    }
    fn failing(&self) -> bool {
        self.failures > 0
    }
    fn reset(&mut self) {
        self.failures = 0;
    }
}

/// Keeps the journal and the server exchanging: one request at a time, made
/// from the journal as it is when it goes out.
pub struct Worker {
    config: Config,
    on_reply: OnReply,
    /// `None` once it is found gone, until the next request needs it.
    exchanger: Option<Exchanger>,
    /// A request is with the exchanger.
    busy: bool,
    /// The reply to it is not for the journal as it was opened since.
    discard_inflight: bool,
    /// When to send the next request, on the boot clock, unless woken.
    due: u64,
    wake: bool,
    /// Stopped until the user has put something right.
    halted: bool,
    last_tick: Option<u64>,
    network: Backoff,
    /// Of writing the journal for what a reply brought.
    writes: Backoff,
    /// The exchanger was found gone, and that was told: until a reply comes,
    /// finding its successor gone too is not news.
    stop_told: bool,
}

impl Worker {
    pub fn start(config: Config) -> io::Result<Self> {
        config.endpoint().map_err(io::Error::other)?;
        let on_reply = OnReply::default();
        Ok(Self {
            exchanger: Some(Exchanger::start(config.clone(), on_reply.clone())?),
            config,
            on_reply,
            busy: false,
            discard_inflight: false,
            due: 0,
            wake: true,
            halted: false,
            last_tick: None,
            network: Backoff::default(),
            writes: Backoff::default(),
            stop_told: false,
        })
    }

    /// Have `f` called when a reply is ready for the next tick to take in,
    /// so nobody has to wait for a tick that comes round by itself. It is
    /// called on the worker's thread, and must only pass the word on. The
    /// first one set is kept.
    pub fn on_reply(&self, f: impl Fn() + Send + Sync + 'static) {
        let _ = self.on_reply.set(Box::new(f));
    }

    pub fn wake(&mut self) {
        self.wake = true;
    }

    pub fn busy(&self) -> bool {
        self.busy
    }

    /// Only the host calls this, after the journal accepted an explicit retry.
    /// History quarantine is checked before reaching this transport reset.
    pub(crate) fn retry(&mut self) {
        self.halted = false;
        self.network.reset();
        self.wake = true;
    }

    /// An engine reopened its durable journal after a panic. Let any old
    /// request finish, then exchange the reopened head/checkpoint. Its receipt
    /// is still idempotent; applying a response to a different journal is not.
    pub fn engine_reopened(&mut self) {
        self.discard_inflight = self.busy;
        self.wake = true;
    }

    /// Call on the existing serialized engine boundary. Only file saves and
    /// bounded channel operations happen here; HTTP is entirely on the worker.
    pub fn tick(&mut self, client: &mut Client, clock: ClockSample) -> WorkerUpdate {
        let mut update = WorkerUpdate::default();
        // The boot clock includes sleep. A resumed main loop should reconnect
        // promptly rather than wait out a pre-sleep network backoff.
        if self
            .last_tick
            .is_some_and(|last| clock.boot.saturating_sub(last) > 5 * SECOND)
        {
            self.wake = true;
        }
        self.last_tick = Some(clock.boot);
        if let Some(reply) = self.reply() {
            self.busy = false;
            if std::mem::take(&mut self.discard_inflight) {
                client.network_failed(None);
            } else {
                match reply {
                    Ok(work) => match work.result {
                        Ok((response, received)) => {
                            self.answered(client, &work.request, response, received, &mut update)
                        }
                        Err(failure) => self.failed(client, failure, clock, &mut update),
                    },
                    Err(failure) => self.failed(client, failure, clock, &mut update),
                }
            }
        }
        // A save that committed short of durable storage is told by whoever
        // was handed it: the change's requester, or the receipt above. Each
        // retry that fails again says nothing new, every tick, so it tells
        // only an outage nobody was handed: one found when the client opened.
        if client.status(clock).state == ConnectionState::Durability {
            if let Err(error) = client.retry_durability() {
                if client.take_open_outage() {
                    update.warnings.push(error.to_string());
                }
            }
        }
        if !self.halted && !self.busy && (self.wake || clock.boot >= self.due) {
            if let Some(request) = client.request() {
                self.wake = false;
                match self.send(request) {
                    Ok(()) => self.busy = true,
                    Err(failure) => self.failed(client, failure, clock, &mut update),
                }
            }
        }
        update
    }

    /// What came of the request that is out, if anything has yet.
    fn reply(&mut self) -> Option<Result<WorkResult, Failure>> {
        if !self.busy {
            return None;
        }
        match self.exchanger.as_ref().map(|e| e.replies.try_recv()) {
            Some(Ok(work)) => Some(Ok(work)),
            Some(Err(TryRecvError::Empty)) => None,
            Some(Err(TryRecvError::Disconnected)) | None => {
                self.exchanger = None;
                Some(Err(Failure::Stopped))
            }
        }
    }

    /// Hand a request to the exchanger, starting another if it has gone.
    fn send(&mut self, request: ExchangeRequest) -> Result<(), Failure> {
        let exchanger = match &self.exchanger {
            Some(exchanger) => exchanger,
            None => self.exchanger.insert(
                Exchanger::start(self.config.clone(), self.on_reply.clone())
                    .map_err(|_| Failure::Stopped)?,
            ),
        };
        exchanger.requests.try_send(request).map_err(|_| {
            self.exchanger = None;
            Failure::Stopped
        })
    }

    /// The server answered; the journal takes it in.
    fn answered(
        &mut self,
        client: &mut Client,
        request: &ExchangeRequest,
        response: ExchangeResponse,
        received: ClockSample,
        update: &mut WorkerUpdate,
    ) {
        self.network.reset();
        self.stop_told = false;
        match client.accept(request, response, received) {
            Ok(outcome) => {
                self.writes.reset();
                update.settlement = outcome.value;
                update
                    .warnings
                    .extend(outcome.warning.map(|w| w.to_string()));
                // With more to send, go on at once.
                self.wake |= !client.envelope().pending.is_empty();
                self.due = received.boot.saturating_add(POLL_SECS * SECOND);
            }
            Err(JournalError::Refused(error)) => {
                update.warnings.push(error);
                self.halt(
                    client,
                    "Sync could not reconcile the response. Check storage and server configuration, then retry; pending commands are retained.",
                    false,
                    update,
                );
            }
            // The journal could not be written. Told when that begins; tried
            // again less and less often, saying nothing new, until a write
            // works.
            Err(JournalError::Unsaved(error)) => {
                client.network_failed(None);
                if !self.writes.failing() {
                    update.warnings.push(error.to_string());
                }
                let wait = self.writes.after_failure();
                self.due = received.boot.saturating_add(wait * SECOND);
            }
        }
    }

    /// The request came to nothing. What may pass is tried again, and until
    /// it has failed twice running nothing is made of it.
    fn failed(
        &mut self,
        client: &mut Client,
        failure: Failure,
        clock: ClockSample,
        update: &mut WorkerUpdate,
    ) {
        if !failure.retryable() {
            update.warnings.push(failure.to_string());
            let recovery = failure.recovery_required();
            self.halt(client, &failure.to_string(), recovery, update);
            return;
        }
        if failure == Failure::Stopped && !std::mem::replace(&mut self.stop_told, true) {
            update.warnings.push(failure.to_string());
        }
        if self.network.failing() {
            client.network_failed((failure != Failure::Network).then(|| failure.to_string()));
        }
        let wait = self.network.after_failure();
        self.due = clock.boot.saturating_add(wait * SECOND);
    }

    /// Send nothing more until the user has seen to it.
    fn halt(
        &mut self,
        client: &mut Client,
        message: &str,
        recovery: bool,
        update: &mut WorkerUpdate,
    ) {
        self.halted = true;
        // What saving that said: a warning when it committed short of
        // durable storage, or why it could not be saved at all.
        update
            .warnings
            .extend(match client.suspend(message, recovery) {
                Ok(outcome) => outcome.warning.map(|w| w.to_string()),
                Err(error) => Some(error.to_string()),
            });
    }

    /// Leave the worker as one whose thread died has it: `sending` if it
    /// died with a request in hand.
    #[cfg(test)]
    pub(crate) fn lose_thread(&mut self, sending: bool) {
        self.exchanger = Some(Exchanger {
            requests: mpsc::sync_channel(1).0,
            replies: mpsc::sync_channel(1).1,
        });
        self.busy = sending;
    }
}

#[cfg(test)]
mod tests {
    use super::Backoff;

    #[test]
    fn the_wait_after_failures_starts_at_none_and_grows_to_half_a_minute() {
        let mut backoff = Backoff::default();
        let waits: Vec<u64> = (0..8).map(|_| backoff.after_failure()).collect();
        assert_eq!(waits, [0, 1, 2, 4, 8, 16, 30, 30]);
        backoff.failures = u32::MAX;
        assert_eq!(backoff.after_failure(), Backoff::LONGEST_SECS);
        backoff.reset();
        assert!(!backoff.failing());
        assert_eq!(backoff.after_failure(), 0);
    }
}
