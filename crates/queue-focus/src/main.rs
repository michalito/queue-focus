mod app;
mod dbus;
mod service;
mod ui;
mod wait;

use adw::prelude::*;
use gtk::{gio, glib};
use qf_core::{EngineError, Outcome, Submitted};
use std::rc::Rc;
use ui::Page;

pub const APP_ID: &str = "org.queuefocus.QueueFocus";

/// The exit status of a command whose change waits for the sync server.
const PENDING_STATUS: i32 = 3;
/// The exit status of a command that waited, and whose change the server
/// refused. Not 1: the service gone mid-wait ends a command with 1, which
/// says nothing of what the server decided.
const REFUSED_STATUS: i32 = 4;

const USAGE: &str = "\
usage: queue-focus [COMMAND]

  toggle          show/hide the queue panel (default)
  queue | show    show the queue panel
  board           show the board
  settings        show the settings page
  add [--wait[=SECS]] [--] [TEXT]
                  add a task (opens quick-add if TEXT omitted)
                  syntax: '!title' -> Now, '#w'/'#p' tag, '@later'/'@side'
                  `--` ends the options: what follows is the task
  done [--wait[=SECS]]
                  complete (delete) the current task
  status          print the current state as JSON
  hide            hide all windows
  service         start in the background only (used by D-Bus activation)
  restart         stop the background service and start it again
  quit            exit the background service until the next request
  version         print the version

With sync on, a change to Now waits for the server: `add` to Now and `done`
print its id and exit with status 3. With --wait they print the id to stderr
and wait for the server's answer, 30 seconds unless told: status 0 when it is
done, 4 when the server refused it, and 3, with the id, when it is still
waiting or the service stopped before the answer came.
";

fn main() -> glib::ExitCode {
    let first_arg = std::env::args().nth(1);
    let restart = first_arg.as_deref() == Some("restart");
    match first_arg.as_deref() {
        Some("version" | "--version") => {
            println!(concat!("queue-focus ", env!("CARGO_PKG_VERSION")));
            return glib::ExitCode::from(0);
        }
        Some("service") => {}
        // Nothing to stop: just start the installed binary.
        Some("restart") if !service_running() => return started(ensure_service()),
        _ => {
            ensure_service();
        }
    }
    let app = app::QfApplication::new(APP_ID);

    app.connect_startup(|app| {
        if let Err(error) = app.initialize() {
            eprintln!("queue-focus: {error}; refusing to start to protect the task file");
            app.quit();
            return;
        }
        ui::load_css();
        ui::apply_theme(app.service().settings().theme);
        wait::listen(&app.service());
        // Writes changed settings and keeps the reminder's schedule.
        app.service().run_on_main_loop();
        gtk::Window::set_default_icon_name(APP_ID);
        // Keep running with no windows so the top-bar extension always has a service.
        std::mem::forget(app.hold());
    });

    // Settings changes are written a moment after they are made; the moment
    // the process ends is the one time that wait cannot be afforded.
    app.connect_shutdown(|app| {
        if app.ready() {
            wait::abandon();
            app.service().flush();
        }
    });

    app.connect_activate(|app| {
        if app.ready() {
            app.ui().show(Page::Queue);
        }
    });

    app.connect_command_line(|app, cmd| {
        if !app.ready() {
            return glib::ExitCode::from(1);
        }
        glib::ExitCode::from(run_command(app, cmd, &app.ui(), &app.service()) as u8)
    });

    if !restart {
        // A command waiting for the server's answer holds the service's
        // command line open. A service lost meanwhile ends it with an error,
        // though the change it sent may still be applied: the answer is not
        // known, which is what status 3 says.
        let waits = waits_for_answer();
        let serving = if waits {
            match ready_service() {
                Ok(owner) => Some(owner),
                Err(error) => {
                    eprintln!("queue-focus: the service is not ready: {error}");
                    return glib::ExitCode::from(1);
                }
            }
        } else {
            None
        };
        let code = app.run();
        // Every answer the service gives a waiting command is its own status;
        // 1 is what a lost one comes to, or a change refused before it was
        // sent, by a service still there. Only a service known to have taken
        // the command can have lost it: with none at first, nothing was sent.
        let lost = waits
            && code == glib::ExitCode::from(1)
            && serving.is_some()
            && service_owner() != serving;
        if lost {
            eprintln!(
                "queue-focus: the service stopped before the server answered; the change it sent may still be applied"
            );
            return glib::ExitCode::from(PENDING_STATUS as u8);
        }
        return code;
    }
    // A restart is a `quit` sent to the running service, followed by starting
    // it again from here. The service announces that it is stopping on purpose,
    // so the top-bar extension leaves the restart to us.
    let argv0 = std::env::args()
        .next()
        .unwrap_or_else(|| "queue-focus".into());
    let code = app.run_with_args(&[argv0, "quit".into()]);
    if code != glib::ExitCode::from(0) {
        return code;
    }
    if !wait_for_release() {
        eprintln!("queue-focus: the running service did not stop; restart failed");
        return glib::ExitCode::from(1);
    }
    started(ensure_service())
}

fn started(running: bool) -> glib::ExitCode {
    if !running {
        eprintln!("queue-focus: the service could not be started");
    }
    glib::ExitCode::from(u8::from(!running))
}

fn session_bus() -> Option<gio::DBusConnection> {
    gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()
}

fn bus_call(
    conn: &gio::DBusConnection,
    method: &str,
    args: glib::Variant,
) -> Result<glib::Variant, glib::Error> {
    conn.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        method,
        Some(&args),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
    )
}

fn name_has_owner(conn: &gio::DBusConnection) -> bool {
    bus_call(conn, "NameHasOwner", (APP_ID,).to_variant())
        .ok()
        .and_then(|v| v.get::<(bool,)>())
        .map(|(b,)| b)
        .unwrap_or(false)
}

/// The unique name of the process that owns the service's bus name.
/// The process that serves the queue, once it has opened it, for a command
/// that will wait on the server's answer. A service owns its bus name before
/// it opens the queue, and one that cannot open it stops before it takes any
/// command: asked for the queue, the process that owns the name answers once
/// it has opened it, or says why it could not.
fn ready_service() -> Result<String, String> {
    let conn = session_bus().ok_or("no session bus")?;
    // Started for this command and gone before it owned its name, or never
    // started: either way its output was thrown away.
    let owner = service_owner().ok_or("it is not running; run `queue-focus service` to see why")?;
    conn.call_sync(
        Some(&owner),
        dbus::PATH,
        dbus::IFACE,
        "GetState",
        None,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        25_000,
        gio::Cancellable::NONE,
    )
    .map_err(|mut error| {
        // One still starting has not answered in time; one that stopped as
        // it started leaves only the bus to say it went.
        if error.matches(gio::IOErrorEnum::TimedOut)
            || error.matches(gio::DBusError::Timeout)
            || error.matches(gio::DBusError::TimedOut)
        {
            return "it did not finish starting in time; try again shortly".to_string();
        }
        if error.matches(gio::DBusError::NoReply) {
            return "it stopped as it started; run `queue-focus service` to see why".to_string();
        }
        gio::DBusError::strip_remote_error(&mut error);
        error.to_string()
    })?;
    Ok(owner)
}

fn service_owner() -> Option<String> {
    let conn = session_bus()?;
    bus_call(&conn, "GetNameOwner", (APP_ID,).to_variant())
        .ok()?
        .get::<(String,)>()
        .map(|(owner,)| owner)
}

/// Whether this command line is a `done` or an `add` told to wait.
fn waits_for_answer() -> bool {
    let args: Vec<String> = std::env::args().skip(1).take(2).collect();
    matches!(args.first().map(String::as_str), Some("done" | "add"))
        && args
            .get(1)
            .is_some_and(|flag| flag == "--wait" || flag.starts_with("--wait="))
}

fn service_running() -> bool {
    session_bus().is_some_and(|conn| name_has_owner(&conn))
}

/// Make sure a background service owns the bus name so this invocation acts as
/// a short-lived remote rather than becoming the (terminal-blocking) primary.
/// Returns whether the name is owned afterwards.
fn ensure_service() -> bool {
    use std::os::unix::process::CommandExt;
    let Some(conn) = session_bus() else {
        return false;
    };
    if name_has_owner(&conn) {
        return true;
    }
    // Preferred: D-Bus activation (service file installed). The bus replies
    // once the activated service owns the name.
    if bus_call(&conn, "StartServiceByName", (APP_ID, 0u32).to_variant()).is_ok() {
        return true;
    }
    // Fallback: spawn ourselves detached.
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let spawned = std::process::Command::new(exe)
        .arg("service")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn();
    if spawned.is_err() {
        return false;
    }
    poll(|| name_has_owner(&conn))
}

/// Give a service that was just told to quit time to let go of the bus name,
/// so the next activation starts a fresh process.
fn wait_for_release() -> bool {
    let Some(conn) = session_bus() else {
        return false;
    };
    poll(|| !name_has_owner(&conn))
}

/// Check `done` every 100 ms for up to five seconds.
fn poll(done: impl Fn() -> bool) -> bool {
    for _ in 0..50 {
        if done() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

fn run_command(
    app: &app::QfApplication,
    cmd: &gio::ApplicationCommandLine,
    ui: &Rc<ui::Ui>,
    service: &service::SharedService,
) -> i32 {
    let args: Vec<String> = cmd
        .arguments()
        .iter()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    match args.first().map(String::as_str) {
        None | Some("toggle") => ui.toggle(),
        Some("queue") | Some("show") => ui.show(Page::Queue),
        Some("board") => ui.show(Page::Board),
        Some("settings") => ui.show(Page::Settings),
        Some("hide") => ui.hide(),
        Some("service") => {}
        // The remote that sends `restart` starts the service again itself.
        Some("quit") | Some("restart") => {
            // Settings not written yet are written now, while there is still
            // someone to tell what went wrong: whoever asked the service to
            // stop, and the top bar. A window would close before it was read.
            let problem = service.write_settings();
            let conn = app.dbus_connection();
            if let Some(problem) = &problem {
                eprintln!("queue-focus: {problem}");
                cmd.printerr_literal(&format!("queue-focus: warning: {problem}\n"));
                if let Some(conn) = &conn {
                    dbus::warn(conn, problem);
                }
            }
            if let Some(conn) = &conn {
                dbus::announce_stopping(conn);
            }
            app.quit();
        }
        Some("version") | Some("--version") => {
            cmd.print_literal(concat!("queue-focus ", env!("CARGO_PKG_VERSION"), "\n"));
        }
        Some("done") => {
            let Some((wait, _)) = waiting(cmd, &args[1..]) else {
                return 2;
            };
            // The task, as it was when sent: by the server's answer it is gone.
            let title = service.store().current().map(|t| t.title.clone());
            match service.complete_current() {
                Ok(Submitted::Applied(outcome)) => match warned(cmd, outcome) {
                    Some(t) => cmd.print_literal(&format!("done: {}\n", t.title)),
                    None => cmd.print_literal("nothing in Now\n"),
                },
                Ok(Submitted::Pending(command)) => {
                    let done = format!("done: {}\n", title.unwrap_or_default());
                    return sent(service, cmd, command, wait, done);
                }
                Err(e) => {
                    cmd.printerr_literal(&format!("queue-focus: {e}\n"));
                    return 1;
                }
            }
        }
        Some("status") => {
            let json = service.engine().state_json();
            cmd.print_literal(&format!("{json}\n"));
        }
        Some("add") => {
            let Some((wait, words)) = waiting(cmd, &args[1..]) else {
                return 2;
            };
            let text = words.join(" ");
            if text.trim().is_empty() && wait.is_some() {
                cmd.printerr_literal("nothing to add\n");
                return 1;
            }
            if text.trim().is_empty() {
                ui.quick_add_dialog();
            } else {
                match service.request(|e| e.add(&text, None)) {
                    Ok(Submitted::Applied(outcome)) => {
                        let id = warned(cmd, outcome);
                        cmd.print_literal(&format!("added #{id}\n"));
                    }
                    Ok(Submitted::Pending(command)) => {
                        return sent(service, cmd, command, wait, "added to Now\n".into());
                    }
                    Err(EngineError::InvalidArgument(message)) if message == "empty title" => {
                        cmd.printerr_literal("nothing to add\n");
                        return 1;
                    }
                    Err(e) => {
                        cmd.printerr_literal(&format!("queue-focus: {e}\n"));
                        return 1;
                    }
                }
            }
        }
        Some("-h") | Some("--help") | Some("help") => cmd.print_literal(USAGE),
        Some(other) => {
            cmd.printerr_literal(&format!("unknown command: {other}\n\n{USAGE}"));
            return 2;
        }
    }
    0
}

/// Print an applied change's durability warning, and hand back its value.
fn warned<R>(cmd: &gio::ApplicationCommandLine, outcome: Outcome<R>) -> R {
    let (value, warning) = outcome.into_parts();
    if let Some(warning) = warning {
        cmd.printerr_literal(&format!("queue-focus: warning: {warning}\n"));
    }
    value
}

/// A change to the shared Now went to the sync server, which decides it.
/// Neither done nor failed, so neither status 0 nor 1: running the command
/// again would only be refused while this one waits.
fn pending(cmd: &gio::ApplicationCommandLine, command: qf_core::sync::Id) -> i32 {
    cmd.print_literal(&format!("{}\n", qf_core::pending_message(command)));
    PENDING_STATUS
}

/// A change to the shared Now was sent. Told to wait for `secs`, the command
/// waits for the server's answer, saying `applied` if it is done; else it is
/// pending. Waiting, the status returned stands until the answer replaces it.
fn sent(
    service: &service::SharedService,
    cmd: &gio::ApplicationCommandLine,
    command: qf_core::sync::Id,
    wait: Option<u32>,
    applied: String,
) -> i32 {
    match wait {
        Some(secs) => {
            wait::wait(service, cmd, command, secs, applied);
            PENDING_STATUS
        }
        None => pending(cmd, command),
    }
}

/// `--wait` or `--wait=SECS` at the head of `args`: how long to wait for the
/// server's answer, if at all, and the arguments after it, past a `--` that
/// ends the options. `None`, with the usage told, for a wait that is not a
/// whole number of seconds.
fn waiting<'a>(
    cmd: &gio::ApplicationCommandLine,
    args: &'a [String],
) -> Option<(Option<u32>, &'a [String])> {
    let (wait, rest) = match args.first().map(String::as_str) {
        Some("--wait") => (Some(wait::WAIT_SECS), &args[1..]),
        Some(flag) if flag.starts_with("--wait=") => match flag["--wait=".len()..].parse::<u32>() {
            Ok(secs) if secs > 0 => (Some(secs), &args[1..]),
            _ => {
                cmd.printerr_literal(&format!("bad wait: {flag}\n\n{USAGE}"));
                return None;
            }
        },
        _ => (None, args),
    };
    let rest = match rest.first().map(String::as_str) {
        Some("--") => &rest[1..],
        _ => rest,
    };
    Some((wait, rest))
}
