//! Renaming a task in place: an entry stands in for its title until Enter
//! commits or Escape abandons. The edit lives here rather than in the widget,
//! so a rebuild triggered by another client does not lose what was typed.
use super::Rendered;
use crate::ui::{Page, Ui};
use adw::prelude::*;
use gtk::{gdk, glib};
use qf_core::{Bucket, Store, MAX_TITLE_CHARS};
use std::rc::Rc;

/// The task being renamed, and the text typed so far.
pub(in crate::ui) struct Rename {
    id: u64,
    text: String,
    /// Set until the editor first has the keyboard, so the old title is
    /// selected once rather than on every rebuild.
    fresh: bool,
}

impl Ui {
    pub(in crate::ui) fn begin_rename(self: &Rc<Self>, id: u64) {
        let Some((title, bucket)) = self
            .service
            .store()
            .get(id)
            .map(|t| (t.title.clone(), t.bucket))
        else {
            return;
        };
        // Never put an editor somewhere the user cannot see it.
        if bucket == Bucket::Later && self.current_page() == Page::Queue {
            self.set_later_open(true);
        }
        *self.rename.borrow_mut() = Some(Rename {
            id,
            text: title,
            fresh: true,
        });
        self.rebuild();
    }

    /// Whether `id`'s title is an editor on `page`. Both pages hold a widget
    /// per task, but only the visible one may host it: otherwise the rebuild
    /// gives the keyboard to a widget nobody can see.
    pub(super) fn renames_on(&self, id: u64, page: Page) -> bool {
        self.rename.borrow().as_ref().is_some_and(|r| r.id == id) && page == self.current_page()
    }

    /// Drop a rename whose task is not in `store`: a rename outlives neither
    /// its task nor a change that removes it.
    pub(super) fn drop_stale_rename(&self, store: &Store) {
        let mut rename = self.rename.borrow_mut();
        if rename.as_ref().is_some_and(|r| store.get(r.id).is_none()) {
            *rename = None;
        }
    }

    /// Give the editor the keyboard once the rebuild that drew it is done,
    /// with the old title selected the first time.
    pub(super) fn focus_rename_entry(&self, entry: gtk::Entry) {
        let fresh = self
            .rename
            .borrow_mut()
            .as_mut()
            .is_some_and(|r| std::mem::replace(&mut r.fresh, false));
        glib::idle_add_local_once(move || {
            entry.grab_focus();
            if fresh {
                entry.select_region(0, -1);
            } else {
                entry.set_position(-1);
            }
        });
    }

    /// An entry standing in for a title. Enter commits, Escape and losing focus
    /// abandon; both are deferred so the widget is done with itself first.
    pub(super) fn rename_entry(self: &Rc<Self>, id: u64, rendered: &mut Rendered) -> gtk::Entry {
        let text = self
            .rename
            .borrow()
            .as_ref()
            .map(|r| r.text.clone())
            .unwrap_or_default();
        let entry = gtk::Entry::builder()
            .text(text)
            .max_length(MAX_TITLE_CHARS as i32)
            .hexpand(true)
            .css_classes(["rename-entry"])
            .build();

        let this = self.clone();
        entry.connect_changed(move |e| {
            if let Some(rename) = this.rename.borrow_mut().as_mut() {
                rename.text = e.text().to_string();
            }
        });
        let this = self.clone();
        entry.connect_activate(move |e| {
            // Enter ends the rename here and now, so that a rebuild before
            // the request runs draws the title rather than another editor,
            // and nothing that happens meanwhile can take the edit back.
            if this.rename.borrow_mut().take_if(|r| r.id == id).is_none() {
                return;
            }
            let text = e.text().to_string();
            let this = this.clone();
            glib::idle_add_local_once(move || {
                this.request(|s| s.rename(id, &text));
                // A rename that changed the title rebuilt the rows. One that
                // was refused, or changed nothing, left the editor standing,
                // and nothing else will take it down: put the title back.
                if this.rename_editor_standing() {
                    this.rebuild();
                }
            });
        });
        let this = self.clone();
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, _| match key {
            gdk::Key::Escape => {
                this.cancel_rename();
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        });
        entry.add_controller(keys);
        let (this, editor) = (self.clone(), entry.downgrade());
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(move |_| {
            // Focus also leaves when the whole window is deactivated. Switching
            // away from Queue Focus must not throw the edit away.
            let window_active = this
                .main
                .get()
                .is_some_and(|m| m.window.is_active() && m.window.is_visible());
            // Nor may an editor a rebuild has replaced, which can hear that
            // it lost the keyboard only after its successor has it.
            let current = editor.upgrade().is_some_and(|e| this.is_rename_editor(&e));
            if window_active && current {
                this.cancel_rename();
            }
        });
        entry.add_controller(focus);

        rendered.rename_entry = Some(entry.clone());
        entry
    }

    /// Whether the last rebuild drew an editor that still stands in a window.
    fn rename_editor_standing(&self) -> bool {
        self.rendered
            .borrow()
            .rename_entry
            .as_ref()
            .is_some_and(|e| e.root().is_some())
    }

    /// Whether `entry` is the editor the last rebuild drew.
    fn is_rename_editor(&self, entry: &gtk::Entry) -> bool {
        self.rendered.borrow().rename_entry.as_ref() == Some(entry)
    }

    /// Abandon the rename, and put the title back once GTK is done with the
    /// editor. A rebuild tearing the editor down is not the user leaving it.
    pub(in crate::ui) fn cancel_rename(self: &Rc<Self>) {
        if self.rebuilding.get() || self.rename.borrow_mut().take().is_none() {
            return;
        }
        let this = self.clone();
        glib::idle_add_local_once(move || this.rebuild());
    }
}
