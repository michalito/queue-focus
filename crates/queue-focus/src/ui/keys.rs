//! What each key does in the main window, and the cheat sheet that says so.
//! The two are kept side by side because they have to agree.
use super::widgets::{is_ctrl, row_id};
use super::{Page, Ui};
use gtk::{gdk, glib};
use qf_core::Bucket;
use std::rc::Rc;

/// The `?` popover, in order.
pub(super) const SHORTCUTS: [(&str, &str); 12] = [
    ("j/k", "move"),
    ("J/K", "reorder"),
    ("⏎", "focus"),
    ("d", "done"),
    ("p", "pause"),
    ("1-4", "bucket"),
    ("t", "tag"),
    ("r", "rename"),
    ("l", "later"),
    ("n", "add"),
    ("b/q", "view"),
    ("Ctrl+,", "settings"),
];

impl Ui {
    pub(super) fn on_key(
        self: &Rc<Self>,
        key: gdk::Key,
        mods: gdk::ModifierType,
    ) -> glib::Propagation {
        if is_ctrl(mods) {
            match key {
                gdk::Key::_1 => self.set_page(Page::Queue),
                gdk::Key::_2 => self.set_page(Page::Board),
                gdk::Key::comma => self.toggle_settings(),
                gdk::Key::w | gdk::Key::q => self.hide(),
                _ => return glib::Propagation::Proceed,
            }
            return glib::Propagation::Stop;
        }
        if self.editable_focused() {
            return glib::Propagation::Proceed;
        }
        // Settings holds controls, not tasks. Letting the row keys through
        // here would complete or retag the current task from a page that
        // never mentions it.
        if self.current_page() == Page::Settings {
            match key {
                gdk::Key::Escape => self.hide(),
                gdk::Key::q => self.set_page(Page::Queue),
                gdk::Key::b => self.set_page(Page::Board),
                gdk::Key::question => self.toggle_shortcuts(),
                _ => return glib::Propagation::Proceed,
            }
            return glib::Propagation::Stop;
        }
        // With nothing focused the row keys act on the current task — the one
        // the page is built around.
        let id = self
            .focused_row()
            .as_ref()
            .and_then(row_id)
            .or_else(|| self.current_id());
        match key {
            gdk::Key::Escape => self.hide(),
            gdk::Key::n | gdk::Key::slash | gdk::Key::a => self.focus_entry(),
            gdk::Key::b => self.set_page(Page::Board),
            gdk::Key::q => self.set_page(Page::Queue),
            gdk::Key::l => self.toggle_later(),
            gdk::Key::j => self.focus_relative(1),
            gdk::Key::k => self.focus_relative(-1),
            gdk::Key::p => {
                self.request(|s| s.toggle_pause());
            }
            gdk::Key::question => self.toggle_shortcuts(),
            gdk::Key::r | gdk::Key::F2 => {
                if let Some(id) = id {
                    self.begin_rename(id);
                }
            }
            _ => {
                let Some(id) = id else {
                    return glib::Propagation::Proceed;
                };
                match key {
                    gdk::Key::J => {
                        self.request(|s| s.shift(id, 1));
                    }
                    gdk::Key::K => {
                        self.request(|s| s.shift(id, -1));
                    }
                    gdk::Key::d | gdk::Key::x | gdk::Key::Delete => self.complete(id),
                    gdk::Key::t => {
                        self.request(|s| s.cycle_tag(id));
                    }
                    gdk::Key::_1 => {
                        self.request(|s| s.promote(id));
                    }
                    gdk::Key::_2 => self.move_key(id, Bucket::Next),
                    gdk::Key::_3 => self.move_key(id, Bucket::Later),
                    gdk::Key::_4 => self.move_key(id, Bucket::Side),
                    _ => return glib::Propagation::Proceed,
                }
            }
        }
        glib::Propagation::Stop
    }

    fn move_key(&self, id: u64, bucket: Bucket) {
        self.request(|s| s.move_to(id, bucket, None));
    }
}
