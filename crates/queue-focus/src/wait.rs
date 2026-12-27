//! Command lines that wait for the server's answer to the change they sent.
//!
//! A change to the shared Now goes to the sync server, which decides it. Run
//! with `--wait`, the command that sent it keeps its command line open until
//! the receipt comes, and ends on what the server decided: done, refused and
//! why, or still waiting once it has waited as long as it was told to.

use crate::cli::Status;
use crate::service::SharedService;
use gtk::prelude::*;
use gtk::{gio, glib};
use qf_core::sync::{Id, ReceiptOutcome, Settlement};
use std::cell::RefCell;
use std::rc::Rc;

/// A command line waiting for the receipt for `command`, and what it says if
/// the change is applied.
struct Waiter {
    command: Id,
    line: gio::ApplicationCommandLine,
    applied: String,
    deadline: glib::SourceId,
}

/// The command lines this service holds open.
#[derive(Default)]
pub struct Waiters {
    waiting: RefCell<Vec<Waiter>>,
}

impl Waiters {
    /// None yet, to be settled by the receipts `service` hears of.
    pub fn listen(service: &SharedService) -> Rc<Waiters> {
        let waiters = Rc::new(Waiters::default());
        let weak = Rc::downgrade(&waiters);
        service.on_settled(move |settlement| {
            if let Some(waiters) = weak.upgrade() {
                waiters.settle(settlement);
            }
        });
        waiters
    }

    /// Hold `line` open until the receipt for `command` comes, then say
    /// `applied`, or why the change was refused; or, after `secs`, that it is
    /// still waiting. The command's id is said at once, where it is no answer,
    /// so whoever waits can look for the change should the service go first.
    /// The receipt may have come already: the status keeps the last one.
    pub fn wait(
        self: &Rc<Self>,
        service: &SharedService,
        line: &gio::ApplicationCommandLine,
        command: Id,
        secs: u32,
        applied: String,
    ) {
        line.printerr_literal(&format!("{}\n", qf_core::pending_message(command)));
        // Nothing more is read from the command line's input, which would hold
        // whatever writes to it until the answer comes.
        if let Some(input) = line.stdin() {
            let _ = input.close(gio::Cancellable::NONE);
        }
        let weak = Rc::downgrade(self);
        let deadline = glib::timeout_add_seconds_local_once(secs, move || {
            // The timer has run, so there is none to take away.
            if let Some(waiter) = weak.upgrade().and_then(|w| w.take(command)) {
                still_waiting(&waiter);
            }
        });
        self.waiting.borrow_mut().push(Waiter {
            command,
            line: line.clone(),
            applied,
            deadline,
        });
        let last = service
            .engine()
            .sync_status()
            .and_then(|status| status.last_focus_settlement.clone());
        if let Some(settlement) = last {
            self.settle(&settlement);
        }
    }

    /// The service is stopping: each command still waiting ends as still
    /// waiting, which it is.
    pub fn abandon(&self) {
        for waiter in self.waiting.take() {
            still_waiting(&waiter);
            waiter.deadline.remove();
        }
    }

    fn settle(&self, settlement: &Settlement) {
        let Some(waiter) = self.take(settlement.command) else {
            return;
        };
        match &settlement.outcome {
            ReceiptOutcome::Applied { .. } => {
                waiter.line.print_literal(&waiter.applied);
                finish(&waiter.line, Status::Done);
            }
            ReceiptOutcome::Rejected { reason } => {
                waiter
                    .line
                    .printerr_literal(&format!("queue-focus: the server refused it: {reason}\n"));
                finish(&waiter.line, Status::Refused);
            }
        }
        waiter.deadline.remove();
    }

    fn take(&self, command: Id) -> Option<Waiter> {
        let mut waiting = self.waiting.borrow_mut();
        let index = waiting.iter().position(|w| w.command == command)?;
        Some(waiting.remove(index))
    }
}

/// Say on `line` that `command` waits for the server's answer.
pub fn pending(line: &gio::ApplicationCommandLine, command: Id) -> Status {
    line.print_literal(&format!("{}\n", qf_core::pending_message(command)));
    Status::Pending
}

fn still_waiting(waiter: &Waiter) {
    let status = pending(&waiter.line, waiter.command);
    finish(&waiter.line, status);
}

fn finish(line: &gio::ApplicationCommandLine, status: Status) {
    line.set_exit_code(status.into());
    line.done();
}
