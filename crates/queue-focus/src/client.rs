//! The short-lived side of `queue-focus`: a command that has the running
//! service do what it says, and starts one first if there is none.
//!
//! The command goes over as GApplication sends it, which every version of the
//! service understands, and which brings back what is printed and the exit
//! status. This process never serves the queue itself: a `queue-focus add`
//! that did would hold on to the terminal it was typed in.

use crate::cli::{Command, Status};
use crate::{dbus, APP_ID};
use gtk::prelude::*;
use gtk::{gio, glib};
use std::ffi::OsString;
use std::time::{Duration, Instant};

/// How long a service may take to start, and then to open its queue.
const START_WAIT: Duration = Duration::from_secs(25);
/// How long one that was told to quit may take to let go of its name.
const STOP_WAIT: Duration = Duration::from_secs(5);

/// The service threw its output away, started from here or by the bus.
const SEE_WHY: &str = "run `queue-focus service` to see why";

/// Have the service run `command`, which is what `words` ask for.
pub fn run(command: &Command, words: &[OsString]) -> glib::ExitCode {
    let ended = Session::open().and_then(|session| session.run(command, words));
    ended.unwrap_or_else(|error| {
        eprintln!("queue-focus: {error}");
        Status::Failed.into()
    })
}

/// The session bus, where the service is.
struct Session(gio::DBusConnection);

impl Session {
    fn open() -> Result<Session, String> {
        gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
            .map(Session)
            .map_err(|error| format!("no session bus: {}", error.message()))
    }

    fn run(&self, command: &Command, words: &[OsString]) -> Result<glib::ExitCode, String> {
        let running = self.owner()?;
        match (command, running) {
            // Nothing to hide or to stop, and nothing to start for it.
            (Command::Hide | Command::Quit, None) => {}
            (Command::Quit, Some(owner)) => self.stop(&owner)?,
            (Command::Restart, running) => {
                if let Some(owner) = running {
                    self.stop(&owner)?;
                }
                self.ready_service()?;
            }
            _ => return self.send(command, words),
        }
        Ok(Status::Done.into())
    }

    fn send(&self, command: &Command, words: &[OsString]) -> Result<glib::ExitCode, String> {
        let owner = self.ready_service()?;
        let code = forward(words);
        // Every answer the service gives a command that waits is a status of
        // its own. `Failed` is a change refused before it was sent, by a
        // service still there, or an answer lost with the service: the change
        // it sent may still be applied, and that is what `Pending` says.
        if command.waits()
            && code == Status::Failed.into()
            && self.owner()?.as_ref() != Some(&owner)
        {
            eprintln!(
                "queue-focus: the service stopped before the server answered; the change it sent may still be applied"
            );
            return Ok(Status::Pending.into());
        }
        Ok(code)
    }

    /// Stop the service that is `owner`. It says that it was asked to, so the
    /// top-bar extension leaves starting it again to whoever wants it.
    fn stop(&self, owner: &str) -> Result<(), String> {
        forward(&["quit".into()]);
        let gone = || Ok(self.owner()?.as_deref() != Some(owner));
        match within(STOP_WAIT, gone)? {
            true => Ok(()),
            false => Err("the running service did not stop".into()),
        }
    }

    /// The process that serves the queue, once it has opened it, started now
    /// if there is none. A service owns its bus name before it opens the
    /// queue: asked for the queue, it answers once it has, or says why it
    /// cannot.
    fn ready_service(&self) -> Result<String, String> {
        if self.owner()?.is_none() {
            self.start()
                .map_err(|error| format!("the service could not be started: {error}"))?;
        }
        let not_ready = |why: String| format!("the service is not ready: {why}");
        let owner = self
            .owner()?
            .ok_or_else(|| not_ready(format!("it stopped as it started; {SEE_WHY}")))?;
        self.0
            .call_sync(
                Some(&owner),
                dbus::PATH,
                dbus::IFACE,
                "GetState",
                None,
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                START_WAIT.as_millis() as i32,
                gio::Cancellable::NONE,
            )
            .map_err(|mut error| {
                not_ready(if timed_out(&error) {
                    "it did not finish starting in time; try again shortly".into()
                } else if error.matches(gio::DBusError::NoReply) {
                    format!("it stopped as it started; {SEE_WHY}")
                } else {
                    gio::DBusError::strip_remote_error(&mut error);
                    error.message().to_string()
                })
            })?;
        Ok(owner)
    }

    /// Start a service, and wait until it owns its name. The bus starts the
    /// installed one; where it knows of none, as in a source tree, this very
    /// program is started on its own.
    fn start(&self) -> Result<(), String> {
        let Err(mut error) = self.ask_bus("StartServiceByName", (APP_ID, 0u32).to_variant()) else {
            return Ok(());
        };
        if !error.matches(gio::DBusError::ServiceUnknown) {
            gio::DBusError::strip_remote_error(&mut error);
            return Err(format!("{}; {SEE_WHY}", error.message()));
        }
        let mut service = spawn_service().map_err(|error| error.to_string())?;
        // One that ends without the name has failed; or another came first,
        // and has it.
        let settled = || {
            let ended = service.try_wait().map_err(|error| error.to_string())?;
            Ok(self.owner()?.is_some() || ended.is_some())
        };
        within(START_WAIT, settled)?;
        match self.owner()? {
            Some(_) => Ok(()),
            None => Err(format!("it stopped as it started; {SEE_WHY}")),
        }
    }

    /// Who owns the service's bus name: another process each time it starts.
    fn owner(&self) -> Result<Option<String>, String> {
        match self.ask_bus("GetNameOwner", (APP_ID,).to_variant()) {
            Ok(owner) => Ok(owner.get::<(String,)>().map(|(owner,)| owner)),
            Err(error) if error.matches(gio::DBusError::NameHasNoOwner) => Ok(None),
            Err(error) => Err(format!("the session bus: {}", error.message())),
        }
    }

    fn ask_bus(&self, method: &str, args: glib::Variant) -> Result<glib::Variant, glib::Error> {
        self.0.call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            method,
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            START_WAIT.as_millis() as i32,
            gio::Cancellable::NONE,
        )
    }
}

/// Have the service run `words` as its command line. A launcher does not
/// become the service where there is none: it fails.
fn forward(words: &[OsString]) -> glib::ExitCode {
    let app = gtk::Application::new(
        Some(APP_ID),
        gio::ApplicationFlags::HANDLES_COMMAND_LINE | gio::ApplicationFlags::IS_LAUNCHER,
    );
    // Read once as a command, so they are text.
    let words = words.iter().map(|word| word.to_string_lossy());
    let line: Vec<_> = std::iter::once("queue-focus".into()).chain(words).collect();
    app.run_with_args(&line)
}

/// This program as the service, in a process group of its own, so that
/// Ctrl+C in the terminal it was started from is not for it.
fn spawn_service() -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    std::process::Command::new(std::env::current_exe()?)
        .arg("service")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
}

fn timed_out(error: &glib::Error) -> bool {
    error.matches(gio::IOErrorEnum::TimedOut)
        || error.matches(gio::DBusError::Timeout)
        || error.matches(gio::DBusError::TimedOut)
}

/// Whether `done` came true within `limit`, asked every 50 ms.
fn within(limit: Duration, mut done: impl FnMut() -> Result<bool, String>) -> Result<bool, String> {
    let deadline = Instant::now() + limit;
    loop {
        if done()? {
            return Ok(true);
        }
        if Instant::now() >= deadline {
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
