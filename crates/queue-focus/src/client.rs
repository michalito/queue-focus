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
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// How long a service may take to start, and then to open its queue.
const START_WAIT: Duration = Duration::from_secs(25);
/// How long one may take to quit, from when it is told to until it has let go
/// of its name.
const STOP_WAIT: Duration = Duration::from_secs(10);
/// How often the bus is asked who has the name, while that is waited for.
const POLL: Duration = Duration::from_millis(50);

/// What the bus answers for a process that went with a call unanswered. Any
/// other error is the answer to a call that nobody took.
const NO_REPLY: &str = "org.freedesktop.DBus.Error.NoReply";

/// The service threw its output away, started from here or by the bus.
const SEE_WHY: &str = "run `queue-focus service` to see why";

/// Have the service run `command`.
pub fn run(command: &Command) -> glib::ExitCode {
    let ended = Session::open().and_then(|session| session.run(command));
    ended.unwrap_or_else(|error| {
        crate::complain(error);
        Status::Failed.into()
    })
}

/// What came back for a command that was sent to the service.
enum Reply {
    /// The service's own answer, whatever it was.
    Answer(glib::ExitCode),
    /// None: the service was told, and went. What it did is not known.
    Lost,
    /// The command did not get there, and this is why.
    Untold(String),
}

/// The session bus, where the service is.
struct Session(gio::DBusConnection);

impl Session {
    fn open() -> Result<Session, String> {
        gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)
            .map(Session)
            .map_err(|error| format!("no session bus: {}", error.message()))
    }

    fn run(&self, command: &Command) -> Result<glib::ExitCode, String> {
        match (command, self.owner()?) {
            // Nothing to hide or to stop, and nothing to start for it.
            (Command::Hide | Command::Quit, None) => Ok(Status::Done.into()),
            (Command::Quit, Some(owner)) => self.stop(&owner),
            (Command::Hide, Some(owner)) => {
                let _limit = give_up_after(STOP_WAIT, "the running service does not answer");
                match self.forward(command, &owner) {
                    Reply::Answer(code) => Ok(code),
                    // Its windows go with it.
                    Reply::Lost | Reply::Untold(_) => {
                        self.await_gone(&owner)?;
                        Ok(Status::Done.into())
                    }
                }
            }
            (Command::Restart, running) => {
                // However it went, it is gone, which is what was wanted.
                if let Some(owner) = running {
                    self.stop(&owner)?;
                }
                self.await_service()?;
                Ok(Status::Done.into())
            }
            _ => {
                let owner = self.await_service()?;
                match self.forward(command, &owner) {
                    Reply::Answer(code) => Ok(code),
                    Reply::Lost if command.waits() => {
                        crate::complain("the service stopped before the server answered; the change it sent may still be applied");
                        Ok(Status::Pending.into())
                    }
                    Reply::Lost => Ok(Status::Failed.into()),
                    Reply::Untold(why) => Err(why),
                }
            }
        }
    }

    /// Have the service that is `owner` run `command`.
    ///
    /// GApplication would send it to whoever has the service's name by then,
    /// and have the bus start a service if nobody has. What it sends is
    /// addressed to `owner` instead, which nobody else ever is. And it makes
    /// one status of whatever went wrong, so what came back is looked at here.
    fn forward(&self, command: &Command, owner: &str) -> Reply {
        let to = owner.to_string();
        let sent = AtomicU32::new(0);
        let (heard, reply) = mpsc::channel();
        let filter = self.0.add_filter(move |_, message, incoming| {
            if incoming {
                let sent = sent.load(Ordering::SeqCst);
                if sent != 0 && message.reply_serial() == sent {
                    let _ = heard.send(message.error_name());
                }
            } else if message.destination().as_deref() == Some(APP_ID) {
                if message.member().as_deref() == Some("CommandLine") {
                    sent.store(message.serial(), Ordering::SeqCst);
                }
                if let Ok(addressed) = message.copy() {
                    addressed.set_destination(Some(&to));
                    return Some(addressed);
                }
            }
            Some(message.clone())
        });
        let launched = launch(command);
        self.0.remove_filter(filter);
        match (launched, reply.try_recv()) {
            (Err(why), _) => Reply::Untold(why),
            (Ok(code), Ok(None)) => Reply::Answer(code),
            (Ok(_), Ok(Some(error))) if error != NO_REPLY => {
                Reply::Untold("the service stopped before the command reached it".into())
            }
            (Ok(_), _) => Reply::Lost,
        }
    }

    /// Stop the service that is `owner`, and wait until it has let go of its
    /// name. It says that it was asked to, so the top-bar extension leaves
    /// starting it again to whoever wants it.
    fn stop(&self, owner: &str) -> Result<glib::ExitCode, String> {
        let _limit = give_up_after(STOP_WAIT, "the running service did not stop");
        let reply = self.forward(&Command::Quit, owner);
        self.await_gone(owner)?;
        Ok(match reply {
            Reply::Answer(code) => code,
            // It was on its way already, which leaves nothing to stop.
            Reply::Untold(_) => Status::Done.into(),
            // It may not have written what it should have.
            Reply::Lost => Status::Failed.into(),
        })
    }

    /// Wait until the service that is `owner` has let go of its name.
    fn await_gone(&self, owner: &str) -> Result<(), String> {
        while self.owner()?.as_deref() == Some(owner) {
            std::thread::sleep(POLL);
        }
        Ok(())
    }

    /// The service that has opened the queue, started now if there is none. A service owns its bus name before it opens the queue: asked for
    /// the queue, it answers once it has, or says why it cannot.
    fn await_service(&self) -> Result<String, String> {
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
        let deadline = Instant::now() + START_WAIT;
        while Instant::now() < deadline {
            // One that ends without the name has failed; or another came
            // first, and has it.
            let ended = service.try_wait().map_err(|error| error.to_string())?;
            if self.owner()?.is_some() {
                return Ok(());
            }
            if ended.is_some() {
                break;
            }
            std::thread::sleep(POLL);
        }
        Err(format!("it stopped as it started; {SEE_WHY}"))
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

/// Run `command` as a GApplication, which is on the session bus by the same
/// connection as `Session`. A launcher does not become the service: where it
/// finds none, it fails.
fn launch(command: &Command) -> Result<glib::ExitCode, String> {
    let app = gtk::Application::new(
        Some(APP_ID),
        gio::ApplicationFlags::HANDLES_COMMAND_LINE | gio::ApplicationFlags::IS_LAUNCHER,
    );
    app.register(gio::Cancellable::NONE)
        .map_err(|error| format!("the service cannot be reached: {}", error.message()))?;
    let mut line = command.words();
    line.insert(0, "queue-focus".into());
    Ok(app.run_with_args(&line))
}

/// This program as the service, on its own: in a process group that Ctrl+C in
/// the terminal does not reach, and without the files this one was handed. A
/// lock held on one would be held for as long as the service runs.
fn spawn_service() -> std::io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    let mut service = Command::new(std::env::current_exe()?);
    service
        .arg("service")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    // SAFETY: between fork and exec, a system call and nothing else. It marks
    // the files to be closed by exec rather than closing them, as one is how
    // the standard library hears that exec failed.
    // Where the kernel does not know it, they are left as they were.
    unsafe {
        service.pre_exec(|| {
            let how = libc::CLOSE_RANGE_CLOEXEC as libc::c_int;
            libc::close_range(3, libc::c_uint::MAX, how);
            Ok(())
        });
    }
    service.spawn()
}

fn timed_out(error: &glib::Error) -> bool {
    error.matches(gio::IOErrorEnum::TimedOut)
        || error.matches(gio::DBusError::Timeout)
        || error.matches(gio::DBusError::TimedOut)
}

/// End this process with `error`, unless what is returned is dropped within
/// `limit`. GApplication waits for an answer as long as it takes, on a loop of
/// its own that nothing else can end. Nor may this wait for whoever reads the
/// error, who may not be reading, or for what the C library would tidy up,
/// which that loop may be in the middle of.
fn give_up_after(limit: Duration, error: &'static str) -> mpsc::Sender<()> {
    let (guard, dropped) = mpsc::channel();
    std::thread::spawn(move || {
        if dropped.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout) {
            let (said, heard) = mpsc::channel::<()>();
            std::thread::spawn(move || {
                crate::complain(error);
                drop(said);
            });
            let _ = heard.recv_timeout(Duration::from_secs(1));
            // SAFETY: it ends the process, and touches nothing of it.
            unsafe { libc::_exit(Status::Failed as libc::c_int) };
        }
    });
    guard
}
