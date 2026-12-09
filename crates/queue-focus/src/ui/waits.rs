//! The changes a window sent that wait for the sync server.
//!
//! A change to the shared Now or its timer is sent, and the server decides it
//! later. Its receipt comes back as a settlement: as an event, and in the sync
//! status, which keeps the last one in case the event was missed and repeats
//! it with every status change after. A window waits only on the commands it
//! sent itself, and the first receipt for one takes its waiter away, so each
//! is told once whichever way it comes first, and another window's receipts
//! are none of its business. Free of GTK, so this is tested on its own.

use qf_core::sync::{Id, Settlement};

/// What a command's receipt has to settle in the window that sent it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Waiter<E> {
    /// A change made with a button, a key or a drop: only a refusal is told.
    Change,
    /// A task added from an entry, which stays locked until the receipt. It
    /// keeps the text that was sent, and whether it had the keyboard then.
    Add {
        entry: E,
        text: String,
        focused: bool,
    },
}

pub(super) struct Waits<E> {
    waiting: Vec<(Id, Waiter<E>)>,
}

impl<E> Default for Waits<E> {
    fn default() -> Self {
        Waits {
            waiting: Vec::new(),
        }
    }
}

impl<E: PartialEq> Waits<E> {
    /// Wait on `command`, sent for `waiter`.
    pub fn wait(&mut self, command: Id, waiter: Waiter<E>) {
        self.waiting.push((command, waiter));
    }

    /// How many commands wait on a receipt.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.waiting.len()
    }

    /// Whether a receipt for `command` would settle anything.
    pub fn waits_on(&self, command: Id) -> bool {
        self.waiting.iter().any(|(c, _)| *c == command)
    }

    /// Whether `entry` waits on a receipt, and so must not send again.
    pub fn holds(&self, entry: &E) -> bool {
        self.waiting
            .iter()
            .any(|(_, waiter)| matches!(waiter, Waiter::Add { entry: e, .. } if e == entry))
    }

    /// The waiter for the command a receipt names, taken away so that the
    /// same receipt arriving again settles nothing.
    pub fn settle(&mut self, settlement: &Settlement) -> Option<Waiter<E>> {
        let index = self
            .waiting
            .iter()
            .position(|(command, _)| *command == settlement.command)?;
        Some(self.waiting.remove(index).1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use qf_core::sync::{ReceiptOutcome, Rejection};

    fn applied(command: Id) -> Settlement {
        Settlement {
            command,
            outcome: ReceiptOutcome::Applied { revision: 1 },
        }
    }

    fn add(entry: &'static str) -> Waiter<&'static str> {
        Waiter::Add {
            entry,
            text: format!("{entry} text"),
            focused: true,
        }
    }

    /// The event and the status both carry a receipt, and the status repeats
    /// it on every change after. Only the first may settle anything.
    #[test]
    fn a_receipt_settles_its_waiter_once_however_often_it_comes() {
        let mut waits = Waits::default();
        let command = Id::new_v4();
        waits.wait(command, add("main"));
        assert!(waits.holds(&"main"));
        assert_eq!(waits.settle(&applied(command)), Some(add("main")));
        assert!(!waits.holds(&"main"), "the entry is given back");
        assert_eq!(waits.settle(&applied(command)), None);
    }

    /// Receipts for commands sent elsewhere — another window, the top bar, the
    /// command line, or before the app started — are not this window's.
    #[test]
    fn a_receipt_for_a_command_sent_elsewhere_settles_nothing() {
        let mut waits: Waits<&str> = Waits::default();
        let mine = Id::new_v4();
        waits.wait(mine, Waiter::Change);
        let elsewhere = Settlement {
            command: Id::new_v4(),
            outcome: ReceiptOutcome::Rejected {
                reason: Rejection::Conflict,
            },
        };
        assert_eq!(waits.settle(&elsewhere), None);
        assert_eq!(waits.settle(&applied(mine)), Some(Waiter::Change));
    }

    /// Each entry is held by its own command, and only by that one.
    #[test]
    fn each_waiter_is_settled_by_its_own_command() {
        let mut waits = Waits::default();
        let (first, second) = (Id::new_v4(), Id::new_v4());
        waits.wait(first, add("main"));
        waits.wait(second, add("quick"));
        assert_eq!(waits.settle(&applied(second)), Some(add("quick")));
        assert!(waits.holds(&"main"));
        assert!(!waits.holds(&"quick"));
        assert_eq!(waits.settle(&applied(first)), Some(add("main")));
        assert!(!waits.holds(&"main"));
    }
}
