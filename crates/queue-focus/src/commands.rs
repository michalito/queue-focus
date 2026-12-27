//! What the service does with a command line. GApplication carries it here
//! from the short-lived command that was run, and carries back what is
//! printed and the exit status.

use crate::app::{Open, QfApplication};
use crate::cli::{self, Command, Status};
use crate::wait;
use gtk::gio;
use gtk::prelude::*;
use qf_core::{EngineError, Submitted};

/// Run the command on `line`. One that waits for the sync server keeps its
/// line open: the status returned stands until the answer replaces it.
pub fn run(app: &QfApplication, open: &Open, line: &gio::ApplicationCommandLine) -> Status {
    let words = line.arguments();
    let command = match cli::parse(words.get(1..).unwrap_or_default()) {
        Ok(command) => command,
        Err(error) => {
            line.printerr_literal(&format!("{error}\n"));
            return Status::Usage;
        }
    };
    let Open { service, ui, .. } = open;
    match command {
        Command::Toggle => ui.toggle(),
        Command::Show(page) => ui.show(page),
        Command::Hide => ui.hide(),
        Command::QuickAdd => ui.quick_add_dialog(),
        Command::Add { text, wait } => {
            let result = service.request(|engine| engine.add(&text, None));
            let added = |id| format!("added #{id}\n");
            return answer(open, line, wait, result, added, "added to Now\n".into());
        }
        Command::Done { wait } => {
            // The task, as it was when sent: by the server's answer it is gone.
            let title = service.store().current().map(|t| t.title.clone());
            let result = service.complete_current();
            let done = |title: &str| format!("done: {title}\n");
            let completed = |task: Option<qf_core::Task>| match task {
                Some(task) => done(&task.title),
                None => "nothing in Now\n".into(),
            };
            let confirmed = done(&title.unwrap_or_default());
            return answer(open, line, wait, result, completed, confirmed);
        }
        Command::Status => line.print_literal(&format!("{}\n", service.engine().state_json())),
        // The service's own, or one more, which finds it here.
        Command::Service => {
            if line.is_remote() {
                line.print_literal("the service is already running\n");
            }
        }
        // Whoever sends `restart` starts the service again.
        Command::Quit | Command::Restart => {
            if let Some(problem) = app.stop() {
                line.printerr_literal(&format!("queue-focus: warning: {problem}\n"));
            }
        }
        Command::Version => line.print_literal(cli::VERSION),
        Command::Help => line.print_literal(cli::USAGE),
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
        Err(error) => {
            line.printerr_literal(&format!("queue-focus: {error}\n"));
            Status::Failed
        }
    }
}
