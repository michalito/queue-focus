//! Command lines that wait for the server's answer to the change they sent.
//!
//! A change to the shared Now goes to the sync server, which decides it. Run
//! with `--wait`, the command that sent it keeps its command line open until
//! the receipt comes, and ends on what the server decided: done, refused and
//! why, or still waiting once it has waited as long as it was told to.

use crate::service::SharedService;
use gtk::glib;
use gtk::prelude::*;
use qf_core::sync::{Id, ReceiptOutcome, Settlement};
use std::cell::RefCell;

/// How long `--wait` waits when not told: long enough for a server that can
/// be reached to answer, after an attempt that timed out and one more.
pub const WAIT_SECS: u32 = 30;

/// A command line waiting for the receipt for `command`, and what it says if
/// the change is applied.
struct Waiter {
    command: Id,
    line: gio::ApplicationCommandLine,
    applied: String,
    deadline: Option<glib::SourceId>,
}

thread_local! {
    static WAITING: RefCell<Vec<Waiter>> = const { RefCell::new(Vec::new()) };
}

/// Hear the server's receipts, for as long as the service runs.
pub fn listen(service: &SharedService) {
    service.on_settled(settle);
}

/// Hold `line` open until the receipt for `command` comes, then say
/// `applied`, or why the change was refused; or, after `secs`, that it is
/// still waiting. The command's id is said at once, where it is no answer,
/// so whoever waits can look for the change should the service go first.
/// The receipt may have come already: the status keeps the last one.
pub fn wait(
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
    let deadline = glib::timeout_add_seconds_local_once(secs, move || {
        if let Some(waiter) = take(command) {
            still_waiting(waiter);
        }
    });
    WAITING.with(|waiting| {
        waiting.borrow_mut().push(Waiter {
            command,
            line: line.clone(),
            applied,
            deadline: Some(deadline),
        })
    });
    let last = service
        .engine()
        .sync_status()
        .and_then(|s| s.last_focus_settlement.clone());
    if let Some(settlement) = last {
        settle(&settlement);
    }
}

/// The service is stopping: each command still waiting ends as still
/// waiting, which it is.
pub fn abandon() {
    let waiting = WAITING.with(|waiting| std::mem::take(&mut *waiting.borrow_mut()));
    for mut waiter in waiting {
        if let Some(deadline) = waiter.deadline.take() {
            deadline.remove();
        }
        still_waiting(waiter);
    }
}

fn settle(settlement: &Settlement) {
    let Some(mut waiter) = take(settlement.command) else {
        return;
    };
    if let Some(deadline) = waiter.deadline.take() {
        deadline.remove();
    }
    match &settlement.outcome {
        ReceiptOutcome::Applied { .. } => {
            waiter.line.print_literal(&waiter.applied);
            finish(&waiter.line, 0);
        }
        ReceiptOutcome::Rejected { reason } => {
            waiter
                .line
                .printerr_literal(&format!("queue-focus: the server refused it: {reason}\n"));
            finish(&waiter.line, crate::REFUSED_STATUS);
        }
    }
}

fn take(command: Id) -> Option<Waiter> {
    WAITING.with(|waiting| {
        let mut waiting = waiting.borrow_mut();
        let index = waiting.iter().position(|w| w.command == command)?;
        Some(waiting.remove(index))
    })
}

fn still_waiting(waiter: Waiter) {
    let status = crate::pending(&waiter.line, waiter.command);
    finish(&waiter.line, status);
}

fn finish(line: &gio::ApplicationCommandLine, status: i32) {
    line.set_exit_code(glib::ExitCode::from(status as u8));
    line.done();
}
