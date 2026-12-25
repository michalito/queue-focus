//! The main window's frame: the header bar with its page switch, the entry
//! that adds tasks, the sync line, and the stack of pages under them; and
//! moving between those pages.
use super::keys::SHORTCUTS;
use super::settings::SettingsPage;
use super::tasks::TaskPages;
use super::widgets::clickable;
use super::{Page, Ui};
use adw::prelude::*;
use gtk::glib;
use std::rc::Rc;

const QUEUE_SIZE: (i32, i32) = (400, 640);
const BOARD_SIZE: (i32, i32) = (1040, 640);

/// The main window, built the first time it is shown and kept: closing it
/// only hides it.
pub(super) struct MainWindow {
    pub(super) window: adw::ApplicationWindow,
    stack: adw::ViewStack,
    header: Header,
    /// The entry that adds tasks, and the band it sits in.
    pub(super) entry: gtk::Entry,
    entry_bar: gtk::Box,
    /// The `?` button and its cheat sheet.
    shortcuts: gtk::MenuButton,
    pub(super) tasks: TaskPages,
    pub(super) settings: SettingsPage,
}

/// Header bar furniture that changes with the page.
struct Header {
    bar: adw::HeaderBar,
    switcher: gtk::Box,
    /// The settings page's plain title, worn instead of the switcher.
    title: gtk::Label,
    gear: gtk::Button,
}

impl MainWindow {
    /// The page stack, for a test to change the page as the switcher does.
    #[cfg(test)]
    pub(super) fn stack(&self) -> &adw::ViewStack {
        &self.stack
    }
}

impl Ui {
    pub(super) fn build_main(self: &Rc<Self>) -> MainWindow {
        let window = adw::ApplicationWindow::builder()
            .application(&self.app)
            .title("Queue Focus")
            .default_width(QUEUE_SIZE.0)
            .default_height(QUEUE_SIZE.1)
            .build();

        // Size to the visible page, not to the widest one: the board must not
        // hold the queue's 400px window open.
        let stack = adw::ViewStack::builder()
            .hhomogeneous(false)
            .vhomogeneous(false)
            .build();
        let switcher = view_switcher(&stack);
        let bar = adw::HeaderBar::builder()
            .title_widget(&switcher)
            .decoration_layout(":close")
            .build();
        // Packed end-first: the shortcuts button sits beside the close button
        // and the gear goes to its left, as the design has them.
        let shortcuts = shortcuts_button();
        bar.pack_end(&shortcuts);
        let gear = gtk::Button::builder()
            .child(&gtk::Label::new(Some("⚙")))
            .tooltip_text("Settings (Ctrl+,)")
            .valign(gtk::Align::Center)
            .css_classes(["flat", "hint-btn", "gear-btn"])
            .build();
        clickable(&gear);
        let this = self.clone();
        gear.connect_clicked(move |_| this.toggle_settings());
        bar.pack_end(&gear);
        // The switcher has no place on the settings page; a plain title does.
        let title = gtk::Label::builder()
            .label("Settings")
            .css_classes(["settings-title"])
            .build();

        // The entry that adds tasks, under the header. Escape empties it, and
        // goes back to the tasks once it is empty.
        let entry = self.add_entry(
            &["main-entry"],
            |_| {},
            |ui, entry| {
                if entry.text().is_empty() {
                    ui.focus_first_row();
                } else {
                    entry.set_text("");
                }
            },
        );
        let entry_bar = gtk::Box::builder().css_classes(["entry-bar"]).build();
        entry_bar.append(&entry);

        let (queue, board, tasks) = self.build_task_pages();
        let (settings_page, settings) = self.build_settings_page();
        stack.add_titled(&queue, Some(Page::Queue.name()), "Queue");
        stack.add_titled(&board, Some(Page::Board.name()), "Board");
        stack.add_titled(&settings_page, Some(Page::Settings.name()), "Settings");

        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&bar);
        toolbar.add_top_bar(&entry_bar);
        toolbar.add_top_bar(&self.sync_label());
        toolbar.set_content(Some(&stack));
        window.set_content(Some(&toolbar));
        self.ask_server_when_active(&window);

        // The board wants a wider window; settings keeps the queue's.
        let (this, resized) = (self.clone(), window.clone());
        stack.connect_visible_child_name_notify(move |stack| {
            let page = stack
                .visible_child_name()
                .as_deref()
                .map(Page::parse)
                .unwrap_or(Page::Queue);
            let (width, height) = match page {
                Page::Board => BOARD_SIZE,
                _ => QUEUE_SIZE,
            };
            resized.set_default_size(width, height);
            this.dress_header(page);
            // What a drag held still is over has gone with the page, however
            // the page changed: a key, a request, the switcher, a screen reader.
            super::dnd::forget_hover();
        });

        // Whatever moves a list's lines under a drag held still is known once
        // the window has been laid out and drawn afresh.
        window.connect_realize(|window| {
            if let Some(clock) = window.frame_clock() {
                clock.connect_after_paint(|_| super::dnd::window_drawn());
            }
        });

        let this = self.clone();
        let keys = gtk::EventControllerKey::new();
        keys.connect_key_pressed(move |_, key, _, mods| this.on_key(key, mods));
        window.add_controller(keys);

        let this = self.clone();
        window.connect_close_request(move |_| {
            this.hide();
            glib::Propagation::Stop
        });

        MainWindow {
            window,
            stack,
            header: Header {
                bar,
                switcher,
                title,
                gear,
            },
            entry,
            entry_bar,
            shortcuts,
            tasks,
            settings,
        }
    }

    pub(super) fn set_page(self: &Rc<Self>, page: Page) {
        // The editor belongs to the page it was opened on.
        self.cancel_rename();
        // Wherever the settings page was reached from is where the gear goes
        // back to, whether that was the gear itself or a request over D-Bus.
        let from = self.current_page();
        if page == Page::Settings && from != Page::Settings {
            self.came_from.set(from);
        }
        if let Some(main) = self.main.get() {
            main.stack.set_visible_child_name(page.name());
        }
        self.focus_first_row();
    }

    pub(super) fn current_page(&self) -> Page {
        self.main
            .get()
            .and_then(|m| m.stack.visible_child_name())
            .map(|n| Page::parse(&n))
            .unwrap_or(Page::Queue)
    }

    /// Show the settings page, or leave it for wherever the gear was pressed.
    pub(super) fn toggle_settings(self: &Rc<Self>) {
        if self.current_page() == Page::Settings {
            self.set_page(self.came_from.get());
        } else {
            self.set_page(Page::Settings);
        }
    }

    /// The header bar wears the switcher on the task pages and a plain title
    /// on the settings page, where the gear it came from stays lit.
    pub(super) fn dress_header(&self, page: Page) {
        let Some(main) = self.main.get() else {
            return;
        };
        let header = &main.header;
        let settings = page == Page::Settings;
        if settings {
            header.bar.set_title_widget(Some(&header.title));
            header.gear.add_css_class("active");
        } else {
            header.bar.set_title_widget(Some(&header.switcher));
            header.gear.remove_css_class("active");
        }
        main.entry_bar.set_visible(!settings);
    }

    pub(super) fn toggle_shortcuts(&self) {
        let Some(main) = self.main.get() else {
            return;
        };
        match main.shortcuts.popover() {
            Some(p) if p.is_visible() => main.shortcuts.popdown(),
            _ => main.shortcuts.popup(),
        }
    }

    pub(super) fn focus_entry(&self) {
        if let Some(main) = self.main.get() {
            main.entry.grab_focus();
        }
    }

    /// Whether the keyboard is in something that takes text, where keys are
    /// typing rather than commands.
    pub(super) fn editable_focused(&self) -> bool {
        self.main
            .get()
            .and_then(|m| GtkWindowExt::focus(&m.window))
            .is_some_and(|f| {
                f.is::<gtk::Editable>() || f.ancestor(gtk::Entry::static_type()).is_some()
            })
    }
}

/// Queue / Board as a segmented control. AdwViewSwitcher would insist on an
/// icon per page; the design wants the two words and nothing else.
fn view_switcher(stack: &adw::ViewStack) -> gtk::Box {
    let group = gtk::Box::builder().css_classes(["view-switch"]).build();
    let queue = gtk::ToggleButton::builder()
        .label("Queue")
        .tooltip_text("Queue (q)")
        .active(true)
        .build();
    let board = gtk::ToggleButton::builder()
        .label("Board")
        .tooltip_text("Board (b)")
        .group(&queue)
        .build();
    clickable(&queue);
    clickable(&board);
    group.append(&queue);
    group.append(&board);

    for (button, page) in [(&queue, Page::Queue), (&board, Page::Board)] {
        let stack = stack.clone();
        button.connect_toggled(move |b| {
            if b.is_active() {
                stack.set_visible_child_name(page.name());
            }
        });
    }
    stack.connect_visible_child_name_notify(move |s| {
        match s.visible_child_name().as_deref().map(Page::parse) {
            Some(Page::Board) => board.set_active(true),
            Some(Page::Queue) => queue.set_active(true),
            // Settings hides the switcher. Activating a button here would
            // toggle it, and its handler would pull the stack straight back
            // off the page we have just moved to.
            _ => {}
        }
    });
    group
}

/// The cheat sheet behind the header bar's `?`.
fn shortcuts_button() -> gtk::MenuButton {
    let grid = gtk::Grid::builder()
        .row_spacing(5)
        .column_spacing(12)
        .css_classes(["shortcuts"])
        .build();
    for (i, (key, what)) in SHORTCUTS.iter().enumerate() {
        let key = gtk::Label::builder()
            .label(*key)
            .xalign(0.0)
            .css_classes(["key", "monospace"])
            .build();
        let what = gtk::Label::builder().label(*what).xalign(0.0).build();
        grid.attach(&key, 0, i as i32, 1, 1);
        grid.attach(&what, 1, i as i32, 1, 1);
    }
    let popover = gtk::Popover::builder()
        .child(&grid)
        .has_arrow(false)
        .build();
    // Added, not set: the builder would drop GTK's own `background` class,
    // which resets the font inherited from the button we hang off.
    popover.add_css_class("shortcuts-pop");
    // A child rather than `label`, which drags a dropdown arrow along.
    let button = gtk::MenuButton::builder()
        .child(&gtk::Label::new(Some("?")))
        .tooltip_text("Keyboard shortcuts")
        .popover(&popover)
        .valign(gtk::Align::Center)
        .css_classes(["flat", "hint-btn"])
        .build();
    clickable(&button);
    button
}
