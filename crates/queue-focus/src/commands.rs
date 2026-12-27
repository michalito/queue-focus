//! What the service does with a command line. GApplication carries it here
//! from the short-lived command that was run, and carries back what is
//! printed and the exit status.

use crate::app::{Open, QfApplication};
use crate::cli::{self, Command, Status};
use crate::wait;
use gtk::gio;
use gtk::prelude::*;
use qf_core::{EngineError, Submitted};
use std::fmt::Display;

/// Run the command on `line`. One that waits for the sync server keeps its
/// line open: the status returned stands until the answer replaces it.
pub fn run(app: &QfApplication, line: &gio::ApplicationCommandLine) -> Status {
    let words = line.arguments();
    let command = match cli::parse(words.get(1..).unwrap_or_default()) {
        Ok(command) => command,
        Err(error) => {
            line.printerr_literal(&format!("queue-focus: {error}\n"));
            return Status::Usage;
        }
    };
    let waits = command.waits();
    match (command, app.opened()) {
        // Whoever sends `restart` starts the service again.
        (Command::Quit | Command::Restart, _) => {
            if let Some(problem) = app.stop() {
                line.printerr_literal(&format!("queue-focus: warning: {problem}\n"));
            }
        }
        // The service's own, which has said itself what became of it.
        (Command::Service, _) if !line.is_remote() => {}
        (_, Err(why)) => return refuse(line, why, waits),
        (Command::Service, Ok(_)) => line.print_literal("the service is already running\n"),
        (Command::Toggle, Ok(open)) => open.ui.toggle(),
        (Command::Show(page), Ok(open)) => open.ui.show(page),
        (Command::Hide, Ok(open)) => open.ui.hide(),
        (Command::QuickAdd, Ok(open)) => open.ui.quick_add_dialog(),
        (Command::Add { text, wait }, Ok(open)) => {
            let result = open.service.request(|engine| engine.add(&text, None));
            let added = |id| format!("added #{id}\n");
            return answer(&open, line, wait, result, added, "added to Now\n".into());
        }
        (Command::Done { wait }, Ok(open)) => {
            // The task, as it was when sent: by the server's answer it is gone.
            let title = open.service.store().current().map(|t| t.title.clone());
            let result = open.service.complete_current();
            let done = |title: &str| format!("done: {title}\n");
            let completed = |task: Option<qf_core::Task>| match task {
                Some(task) => done(&task.title),
                None => "nothing in Now\n".into(),
            };
            let confirmed = done(&title.unwrap_or_default());
            return answer(&open, line, wait, result, completed, confirmed);
        }
        (Command::Status, Ok(open)) => {
            line.print_literal(&format!("{}\n", open.service.engine().state_json()));
        }
        (Command::Version, Ok(_)) => line.print_literal(cli::VERSION),
        (Command::Help, Ok(_)) => line.print_literal(cli::USAGE),
    }
    Status::Done
}

/// Say what a change to the queue came to. `applied` words one made at once.
/// One that went to the sync server is neither done nor failed: running the
/// command again would only be refused while it waits. Told to wait, the
/// command stays for the server's answer, and says `confirmed` if it is done.
fn answer<T>(
    open: &Open,
    line: &gio::ApplicationCommandLine,
    wait: Option<u32>,
    result: Result<Submitted<T>, EngineError>,
    applied: impl FnOnce(T) -> String,
    confirmed: String,
) -> Status {
    match result {
        Ok(Submitted::Applied(outcome)) => {
            let (value, warning) = outcome.into_parts();
            if let Some(warning) = warning {
                line.printerr_literal(&format!("queue-focus: warning: {warning}\n"));
            }
            line.print_literal(&applied(value));
            Status::Done
        }
        Ok(Submitted::Pending(command)) => match wait {
            Some(secs) => {
                open.waiters
                    .wait(&open.service, line, command, secs, confirmed);
                Status::Pending
            }
            None => wait::pending(line, command),
        },
        Err(error) => refuse(line, error, wait.is_some()),
    }
}

/// Say why nothing was done, and nothing sent to the sync server: a command
/// that `waits` has to know it from an answer that was lost.
fn refuse(line: &gio::ApplicationCommandLine, why: impl Display, waits: bool) -> Status {
    line.printerr_literal(&format!("queue-focus: {why}\n"));
    if waits {
        Status::Unsent
    } else {
        Status::Failed
    }
}
