//! The entries that add tasks: the main window's, and the quick add window's,
//! which opens on its own from a shortcut. Both take the quick-add syntax and
//! add the same way; they differ only in what follows an add, and Escape.
use super::waits::Waiter;
use super::widgets::is_ctrl;
use super::Ui;
use adw::prelude::*;
use gtk::{gdk, glib};
use qf_core::{Bucket, MAX_TITLE_CHARS};
use std::cell::RefCell;
use std::rc::Rc;

const PLACEHOLDER: &str = "Add…  !now  #w #p  @later @side  (⏎)";

/// The quick add window, built the first time it is asked for and kept.
pub(super) struct QuickWindow {
    pub(super) window: gtk::Window,
    pub(super) entry: gtk::Entry,
    /// The alerts shown over it. A plain window cannot hold an Adwaita
    /// dialog, so each is a window of its own, which has to go with it.
    alerts: RefCell<Vec<glib::WeakRef<adw::AlertDialog>>>,
}

impl QuickWindow {
    /// Hide it, and whatever it was saying with it.
    pub(super) fn hide(&self) {
        self.window.set_visible(false);
        let alerts = std::mem::take(&mut *self.alerts.borrow_mut());
        for alert in alerts.iter().filter_map(glib::WeakRef::upgrade) {
            alert.force_close();
        }
    }

    /// Whether it shows an alert the user has yet to answer.
    pub(super) fn alerting(&self) -> bool {
        self.alerts
            .borrow()
            .iter()
            .filter_map(glib::WeakRef::upgrade)
            .any(|alert| alert.root().is_some())
    }

    /// Its task is added, so it goes: unless it shows an alert, which would
    /// go with it unread. A warning about that very add is one. It stays,
    /// emptied, for the user to read and close.
    pub(super) fn finish(&self, ui: &Rc<Ui>) {
        if !self.alerting() {
            ui.hide();
        }
    }

    /// Keep an alert shown over it, to close with it.
    pub(super) fn keep(&self, alert: &adw::AlertDialog) {
        let mut alerts = self.alerts.borrow_mut();
        alerts.retain(|a| a.upgrade().is_some());
        alerts.push(alert.downgrade());
    }
}

impl Ui {
    /// Tiny floating entry for capture from anywhere.
    pub fn quick_add_dialog(self: &Rc<Self>) {
        if self.quick.get().is_none() {
            let quick = self.build_quick();
            let _ = self.quick.set(quick);
        }
        let quick = self.quick.get().expect("built above");
        quick.window.present();
        quick.entry.grab_focus();
        self.show_untold();
    }

    fn build_quick(self: &Rc<Self>) -> QuickWindow {
        // A task added from here is all it was opened for, and Escape leaves.
        let entry = self.add_entry(
            &["quick-entry"],
            |ui| {
                if let Some(quick) = ui.quick.get() {
                    quick.finish(ui);
                }
            },
            |ui, _| ui.hide(),
        );
        entry.set_width_chars(48);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 4);
        content.append(&entry);
        content.append(&self.sync_label());
        let window = gtk::Window::builder()
            .application(&self.app)
            .title("Add task")
            .resizable(false)
            .child(&content)
            .css_classes(["quick-add"])
            .build();
        self.ask_server_when_active(&window);
        let this = self.clone();
        window.connect_close_request(move |_| {
            if let Some(quick) = this.quick.get() {
                quick.hide();
            }
            glib::Propagation::Stop
        });
        QuickWindow {
            window,
            entry,
            alerts: RefCell::default(),
        }
    }

    /// An entry that adds a task: Enter adds it where the engine puts it, and
    /// Ctrl+Enter makes it the current one. `added` follows a task added at
    /// once, and `escape` is what Escape does.
    pub(super) fn add_entry(
        self: &Rc<Self>,
        classes: &[&str],
        added: fn(&Rc<Ui>),
        escape: fn(&Rc<Ui>, &gtk::Entry),
    ) -> gtk::Entry {
        let entry = gtk::Entry::builder()
            .placeholder_text(PLACEHOLDER)
            .max_length(MAX_TITLE_CHARS as i32)
            .hexpand(true)
            .css_classes(classes.to_vec())
            .build();
        let this = self.clone();
        entry.connect_activate(move |e| {
            if this.submit(e, None) {
                added(&this);
            }
        });
        let this = self.clone();
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |c, key, _, mods| {
            let Some(e) = c.widget().and_downcast::<gtk::Entry>() else {
                return glib::Propagation::Proceed;
            };
            match key {
                gdk::Key::Return | gdk::Key::KP_Enter if is_ctrl(mods) => {
                    if this.submit(&e, Some(Bucket::Now)) {
                        added(&this);
                    }
                }
                gdk::Key::Escape => escape(&this, &e),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        entry.add_controller(keys);
        entry
    }

    /// Add the entry's text (quick-add syntax): to `bucket`, or with none,
    /// where the engine puts such a task. Clears the entry and answers `true`
    /// once the task is added. Text with no title in it adds nothing, and is
    /// no error to show. A task sent to the sync server locks the entry until
    /// the server decides, which is not yet an add.
    pub(super) fn submit(&self, e: &gtk::Entry, bucket: Option<Bucket>) -> bool {
        if self.waits.borrow().holds(e) {
            return false;
        }
        let text = e.text().to_string();
        if qf_core::QuickAdd::parse(&text).is_none() {
            return false;
        }
        let waiter = Waiter::Add {
            entry: e.clone(),
            text: text.clone(),
            focused: e.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN),
        };
        let added = self
            .request_for(waiter, |engine| engine.add(&text, bucket))
            .done()
            .is_some();
        if added {
            e.set_text("");
        }
        added
    }
}

/// Lock an entry whose task waits for the server. It lets go of the keyboard
/// first: an entry made insensitive while it has it is never told it lost it.
pub(super) fn lock(entry: &gtk::Entry) {
    if entry.state_flags().contains(gtk::StateFlags::FOCUS_WITHIN) {
        if let Some(root) = entry.root() {
            root.set_focus(None::<&gtk::Widget>);
        }
    }
    entry.set_sensitive(false);
}

/// Give a locked entry back, with the keyboard if it had it when it was
/// locked and nothing has taken it since.
pub(super) fn unlock(entry: &gtk::Entry, focused: bool) {
    entry.set_sensitive(true);
    let window = entry.root().and_downcast::<gtk::Window>();
    if focused && window.is_some_and(|w| w.is_visible() && GtkWindowExt::focus(&w).is_none()) {
        entry.grab_focus();
    }
}
