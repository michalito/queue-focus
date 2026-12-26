//! Process lifetime resources stay outside the recoverable engine.
use crate::{setup::SETUP_FILE, Config, Worker, WorkerUpdate, CONFIG_FILE};
use qf_core::{sync::*, Engine};
use std::{fs, io, path::Path};

pub struct Host {
    _lock: DataLock,
    worker: Option<Worker>,
    /// The clock could not be read, and that has been told: every pump after
    /// finds it so, and says nothing new.
    clock_failed: bool,
    /// What a save made on opening had to say, for the first pump to tell.
    untold: Option<String>,
}

impl Host {
    /// Acquire before reading state. Even a standalone app prevents setup
    /// from converting its files underneath the running process.
    pub fn open(directory: &Path) -> io::Result<(Self, Engine, Option<String>)> {
        Self::open_at(directory, qf_core::unix_now)
    }

    pub fn open_at(
        directory: &Path,
        now: impl FnOnce() -> u64,
    ) -> io::Result<(Self, Engine, Option<String>)> {
        let lock = DataLock::acquire(directory)?;
        let (mut engine, warning) = open_engine_at(directory, now)?;
        let mut untold = None;
        let worker = match engine.sync_status().map(|status| status.state) {
            None => None,
            Some(state) => {
                // What stopped sync last time may have passed since, or been
                // put right: a start tries again, with the same commands. If
                // it has not, the server says so again.
                if state == ConnectionState::NeedsAttention {
                    untold = match engine.retry_sync() {
                        Ok(saved) => saved.warning.map(|w| w.to_string()),
                        Err(error) => Some(error.to_string()),
                    };
                }
                Some(Worker::start(Config::load(directory)?)?)
            }
        };
        Ok((
            Self {
                _lock: lock,
                worker,
                clock_failed: false,
                untold,
            },
            engine,
            warning,
        ))
    }

    /// Have `f` called when a reply from the server is ready for `pump` to
    /// take in. It is called on another thread, and must only pass the word
    /// on to the one that pumps. Never called for a standalone queue.
    pub fn on_reply(&self, f: impl Fn() + Send + Sync + 'static) {
        if let Some(worker) = &self.worker {
            worker.on_reply(f);
        }
    }

    /// Ask the server at the next pump, rather than when it is next due.
    pub fn wake(&mut self) {
        if let Some(worker) = &mut self.worker {
            worker.wake();
        }
    }

    pub fn retry_sync(
        &mut self,
        engine: &mut Engine,
    ) -> Result<qf_core::Outcome<()>, qf_core::EngineError> {
        let outcome = engine.retry_sync()?;
        if let Some(worker) = &mut self.worker {
            worker.retry();
        }
        Ok(outcome)
    }

    /// Export without releasing the source lock or changing its pending work.
    pub fn export(&self, engine: &Engine, destination: &Path) -> crate::setup::Result<()> {
        let envelope = engine.sync_envelope().ok_or("sync is not enabled")?;
        crate::setup::export_snapshot(
            destination,
            engine.store(),
            &serde_json::to_value(envelope)?,
            engine.settings(),
        )
    }

    pub fn engine_reopened(&mut self) {
        if let Some(worker) = &mut self.worker {
            worker.engine_reopened();
        }
    }

    /// Channel receive/send and local persistence only. The worker owns HTTP.
    /// A host pumps on every request and every second, so a condition that
    /// lasts, such as a clock that cannot be read, is told when it begins.
    pub fn pump(&mut self, engine: &mut Engine) -> WorkerUpdate {
        // A focus command saved short of durable storage was answered only
        // that it is pending; the host tells the rest.
        let untold = [self.untold.take(), engine.take_untold_warning()];
        let mut update = match ClockSample::now() {
            Ok(clock) => {
                self.clock_failed = false;
                let update = match (&mut self.worker, engine.sync_client_mut()) {
                    (Some(worker), Some(client)) => worker.tick(client, clock),
                    _ => WorkerUpdate::default(),
                };
                engine.refresh_sync(clock);
                update
            }
            Err(error) => WorkerUpdate {
                settlement: None,
                warnings: (!std::mem::replace(&mut self.clock_failed, true))
                    .then(|| error.to_string())
                    .into_iter()
                    .collect(),
            },
        };
        update.warnings.splice(0..0, untold.into_iter().flatten());
        update
    }
}

/// Reopen only while the host still holds its lock. Does not spawn a worker.
/// A partially activated or damaged sync directory must never fall back to
/// standalone mode, even if tasks.json looks readable.
pub fn open_engine(directory: &Path) -> io::Result<(Engine, Option<String>)> {
    open_engine_at(directory, qf_core::unix_now)
}

fn open_engine_at(
    directory: &Path,
    now: impl FnOnce() -> u64,
) -> io::Result<(Engine, Option<String>)> {
    if present(&directory.join(SETUP_FILE))? {
        return Err(io::Error::other("Sync setup is incomplete. Close the app and run qf-sync resume, or export to a new directory."));
    }
    let state = present(&directory.join(STATE_FILE))?;
    let config = present(&directory.join(CONFIG_FILE))?;
    match (state, config) {
        (false, false) => Engine::open(directory, now),
        (true, true) => {
            let config = Config::load(directory)?;
            let client = Client::open(&directory.join(STATE_FILE), config.device)?;
            let mut clock = ClockSample::now()?;
            clock.wall = now();
            Ok(Engine::open_with_sync(directory, client, clock))
        }
        _ => Err(io::Error::other("Sync state or credentials are missing. Restore the missing file or export to a new directory; the queue has not been changed.")),
    }
}

fn present(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A start that cannot save that it tries again says why, once, with the
    /// first pump: not lost, nor passed for a warning about the settings.
    #[test]
    fn a_start_that_cannot_lift_a_suspension_says_so() {
        let mut server = crate::tests::Server::new();
        let directory = server.initialize();
        let state = directory.join(STATE_FILE);
        Client::open(&state, server.config.device)
            .unwrap()
            .suspend("a refusal from before", false)
            .unwrap();
        // The time is asked for once the journal is read. A directory in its
        // place then makes every save fail.
        let (mut host, mut engine, warning) = Host::open_at(&directory, || {
            fs::remove_file(&state).unwrap();
            fs::create_dir(&state).unwrap();
            qf_core::unix_now()
        })
        .unwrap();
        assert!(warning.is_none());
        assert_eq!(host.pump(&mut engine).warnings.len(), 1);
        assert!(host.pump(&mut engine).warnings.is_empty());
        let status = engine.sync_status().unwrap();
        assert_eq!(status.message.as_deref(), Some("a refusal from before"));
    }
}
