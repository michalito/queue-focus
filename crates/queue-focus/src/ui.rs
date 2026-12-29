//! The GNOME app's windows: the main window, whose Queue and Board pages show
//! the tasks and whose Settings page the settings, and the quick add window.
//!
//! `Ui` is the one context every handler holds. It owns the windows, built
//! the first time each is asked for and then kept; what the last rebuild drew,
//! replaced whole by the next; and the few things that outlive both: a rename
//! in progress, the changes waiting for the sync server, and the alerts
//! waiting for a window. The parts of the windows live in modules of their
//! own:
//!
//! - `window`: the main window's frame, and moving between its pages.
//! - `tasks`: the Queue and Board pages, rebuilt on every change, and the
//!   keyboard's way around them; its `hero`, `rows` and `rename` build what
//!   they hold, and `placement` says where each task goes.
//! - `keys`: what each key does.
//! - `add`: the entries that add tasks, and the quick add window.
//! - `settings`: the Settings page.
//! - `dnd`: dragging tasks between buckets.
//! - `widgets`: small builders the others share.
//!
//! Two rules hold throughout. A handler runs its request at once, even when
//! that rebuilds the row it hangs off — GTK keeps an emitting widget alive —
//! except one in a popover, which closes the popover and runs once GTK is
//! done with it. And widget handlers hold the `Ui` strongly, since the
//! widgets go with the window, while service listeners hold it weakly, since
//! the service outlives every window.

use crate::service::SharedService;
use adw::prelude::*;
use gtk::glib;
use qf_core::sync::{Id, ReceiptOutcome, Settlement};
use qf_core::{Engine, EngineError, Submitted, Theme};
use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;

mod add;
mod dnd;
#[cfg(test)]
mod gtk_tests;
mod keys;
mod placement;
mod settings;
mod styles;
mod tasks;
mod waits;
mod widgets;
mod window;

use add::{lock, unlock, QuickWindow};
use tasks::{Rename, Rendered};
use waits::{Waiter, Waits};
use window::MainWindow;

pub fn load_css() {
    styles::load();
}

/// Force the window's colour scheme, or hand it back to the desktop.
pub fn apply_theme(theme: Theme) {
    adw::StyleManager::default().set_color_scheme(match theme {
        Theme::System => adw::ColorScheme::Default,
        Theme::Light => adw::ColorScheme::ForceLight,
        Theme::Dark => adw::ColorScheme::ForceDark,
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Queue,
    Board,
    Settings,
}

impl Page {
    /// The word `Show(view)` and the command line take for a page, and the
    /// name the stack keeps it under.
    pub fn name(self) -> &'static str {
        match self {
            Page::Queue => "queue",
            Page::Board => "board",
            Page::Settings => "settings",
        }
    }

    pub fn parse(s: &str) -> Page {
        match s {
            "board" => Page::Board,
            "settings" => Page::Settings,
            _ => Page::Queue,
        }
    }
}

/// What became of a request made in a window.
enum Answer<R> {
    /// Applied and saved: the queue shows it now.
    Done(R),
    /// Sent to the sync server, which decides; the window waits on it.
    Sent,
    /// Refused, or not saved. The user has been told why.
    Refused,
}

impl<R> Answer<R> {
    /// The value of a change that was applied.
    fn done(self) -> Option<R> {
        match self {
            Answer::Done(value) => Some(value),
            Answer::Sent | Answer::Refused => None,
        }
    }
}

impl Answer<bool> {
    /// Whether a drop was taken: it moved the task, or it went to the server
    /// to decide. Either way the drop is not handed back to GTK as failed.
    fn accepted(self) -> bool {
        matches!(self, Answer::Done(true) | Answer::Sent)
    }
}

pub struct Ui {
    app: adw::Application,
    service: SharedService,
    /// The main window, built the first time it is shown.
    main: OnceCell<MainWindow>,
    /// The quick add window, likewise.
    quick: OnceCell<QuickWindow>,
    /// The page the gear was pressed from, so pressing it again goes back.
    came_from: Cell<Page>,
    /// What the last rebuild drew.
    rendered: RefCell<Rendered>,
    /// Set while a rebuild runs; `dirty` records a change that came meanwhile.
    rebuilding: Cell<bool>,
    dirty: Cell<bool>,
    /// The task being renamed in place, if one is.
    rename: RefCell<Option<Rename>>,
    /// The changes this window sent that wait for the sync server.
    waits: RefCell<Waits<gtk::Entry>>,
    /// Every line that says how sync stands.
    sync_labels: RefCell<Vec<glib::WeakRef<gtk::Label>>>,
    /// Alerts waiting for a window to be shown in: heading, body, in the
    /// order they came, each once, and at most the newest sixteen.
    untold: RefCell<Vec<(String, String)>>,
}

impl Ui {
    pub fn new(app: adw::Application, service: SharedService) -> Rc<Ui> {
        let ui = Rc::new(Ui {
            app,
            service: service.clone(),
            main: OnceCell::new(),
            quick: OnceCell::new(),
            came_from: Cell::new(Page::Queue),
            rendered: RefCell::default(),
            rebuilding: Cell::new(false),
            dirty: Cell::new(false),
            rename: RefCell::new(None),
            waits: RefCell::default(),
            sync_labels: RefCell::default(),
            untold: RefCell::default(),
        });
        let weak = Rc::downgrade(&ui);
        service.on_change(move || {
            if let Some(ui) = weak.upgrade() {
                ui.rebuild();
            }
        });
        let weak = Rc::downgrade(&ui);
        service.on_status_change(move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            ui.update_sync_status();
            // The settlement event can be missed; the status keeps the last
            // receipt. One this window waits on is taken now, before a later
            // one can replace it, and settled once this dispatch is done: a
            // receipt that comes as an event in the same exchange, with what
            // that exchange had to say, settles first, and this then finds
            // nothing waiting.
            if let Some(settlement) = ui.status_receipt() {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(ui) = weak.upgrade() {
                        ui.settle(&settlement);
                    }
                });
            }
        });
        let weak = Rc::downgrade(&ui);
        service.on_settled(move |settlement| {
            if let Some(ui) = weak.upgrade() {
                ui.settle(settlement);
            }
        });
        // A setting changed here, or from another client over D-Bus: put the
        // new values into the controls and act on the ones that show.
        let weak = Rc::downgrade(&ui);
        service.on_settings_change(move || {
            if let Some(ui) = weak.upgrade() {
                apply_theme(ui.service.settings().theme);
                ui.sync_settings();
            }
        });
        // The clocks move with the service's second, while anyone can see them.
        let weak = Rc::downgrade(&ui);
        service.on_tick(move || {
            if let Some(ui) = weak.upgrade() {
                if ui.main.get().is_some_and(|m| m.window.is_visible()) {
                    ui.tick();
                }
            }
        });
        ui
    }

    // ---- public surface ----------------------------------------------

    pub fn show(self: &Rc<Self>, page: Page) {
        let main = self.main_window();
        self.set_page(page);
        main.window.present();
        self.tick();
        self.show_untold();
    }

    /// Hide if focused, otherwise bring the queue to the front.
    pub fn toggle(self: &Rc<Self>) {
        let focused = self
            .main
            .get()
            .is_some_and(|m| m.window.is_visible() && m.window.is_active());
        if focused {
            self.hide();
        } else {
            self.show(Page::Queue);
        }
    }

    pub fn hide(self: &Rc<Self>) {
        self.cancel_rename();
        if let Some(main) = self.main.get() {
            main.window.set_visible(false);
        }
        if let Some(quick) = self.quick.get() {
            quick.hide();
        }
    }

    /// Show an alert in the window the user is looking at, or keep it until
    /// a window is shown: the service usually runs with none, and what it
    /// has to say is said once. The caller has already written it to stderr.
    /// Whether it was shown now.
    pub fn tell(&self, heading: &str, message: &str) -> bool {
        {
            let mut untold = self.untold.borrow_mut();
            if !untold.iter().any(|(h, m)| h == heading && m == message) {
                untold.push((heading.into(), message.into()));
                let excess = untold.len().saturating_sub(16);
                untold.drain(..excess);
            }
        }
        self.show_untold()
    }

    // ---- the windows ---------------------------------------------------

    /// The main window, built the first time it is asked for. Handlers that
    /// fire while it is built find no window yet, and leave it be.
    fn main_window(self: &Rc<Self>) -> &MainWindow {
        if self.main.get().is_none() {
            let main = self.build_main();
            if self.main.set(main).is_err() {
                unreachable!("the main window is built once");
            }
            self.dress_header(self.current_page());
            self.rebuild();
        }
        self.main.get().expect("built above")
    }

    /// Have the server asked as the user comes to `window`, so an outage
    /// that is over does not keep Now from being changed.
    fn ask_server_when_active(&self, window: &impl IsA<gtk::Window>) {
        if self.service.engine().sync_status().is_none() {
            return;
        }
        let service = Rc::downgrade(&self.service);
        window.connect_is_active_notify(move |window| {
            if let Some(service) = service.upgrade().filter(|_| window.is_active()) {
                service.ask_server_soon();
            }
        });
    }

    /// The main window, where changes other than adds are made, once built.
    fn main_toplevel(&self) -> Option<gtk::Window> {
        self.main.get().map(|m| m.window.clone().upcast())
    }

    /// The window an alert goes over: the one the user is in, else the quick
    /// add window, which opens in front of the main one. A dialog presented
    /// on a hidden window is never seen, so only visible ones are offered.
    fn visible_window(&self) -> Option<gtk::Window> {
        let quick = self
            .quick
            .get()
            .filter(|q| q.window.is_visible())
            .map(|q| q.window.clone());
        let main = self
            .main
            .get()
            .filter(|m| m.window.is_visible())
            .map(|m| m.window.clone().upcast::<gtk::Window>());
        let active = [&quick, &main]
            .into_iter()
            .flatten()
            .find(|w| w.is_active())
            .cloned();
        active.or(quick).or(main)
    }

    /// Show the alerts that came while nobody was looking, if a window
    /// shows. Whether one did.
    fn show_untold(&self) -> bool {
        let Some(window) = self.visible_window() else {
            return false;
        };
        let untold = std::mem::take(&mut *self.untold.borrow_mut());
        for (heading, message) in untold {
            self.present_alert(&window, &heading, &message);
        }
        true
    }

    /// An alert over `window`. One over the quick add window is a window of
    /// its own, and is kept to close with it.
    fn present_alert(&self, window: &gtk::Window, heading: &str, message: &str) {
        let dialog = adw::AlertDialog::new(Some(heading), Some(message));
        dialog.add_response("ok", "OK");
        dialog.present(Some(window));
        if let Some(quick) = self.quick.get().filter(|q| &q.window == window) {
            quick.keep(&dialog);
        }
    }

    /// One second of the windows: the clocks, and the countdown to the next
    /// flash.
    fn tick(&self) {
        self.refresh_countdown();
        self.tick_timers();
    }

    // ---- requests ------------------------------------------------------

    /// Run a request made in this window and report on it. A change sent to
    /// the sync server is waited on, so a refusal can be told when it comes.
    fn request<R>(
        &self,
        f: impl FnOnce(&mut Engine) -> Result<Submitted<R>, EngineError>,
    ) -> Answer<R> {
        self.request_for(Waiter::Change, f)
    }

    /// As `request`, for a change that `waiter` waits on if it is sent. A
    /// problem with an add is told over the window it was typed in, and one
    /// with any other change over the main window, where it was made.
    fn request_for<R>(
        &self,
        waiter: Waiter<gtk::Entry>,
        f: impl FnOnce(&mut Engine) -> Result<Submitted<R>, EngineError>,
    ) -> Answer<R> {
        let over = match &waiter {
            Waiter::Add { entry, .. } => entry.root().and_downcast::<gtk::Window>(),
            Waiter::Change => self.main_toplevel(),
        };
        let result = self.service.request(f);
        if let Ok(Submitted::Pending(command)) = result {
            self.wait(command, waiter);
        }
        self.report(result, over.as_ref())
    }

    /// Wait on a command this window sent; an entry that sent it is locked
    /// until its receipt. The status is read at once, which settles a
    /// receipt that came before the wait began.
    fn wait(&self, command: Id, waiter: Waiter<gtk::Entry>) {
        if let Waiter::Add { entry, .. } = &waiter {
            lock(entry);
        }
        self.waits.borrow_mut().wait(command, waiter);
        self.update_sync_status();
        // Its event has gone by already, so nothing else will settle it.
        if let Some(settlement) = self.status_receipt() {
            self.settle(&settlement);
        }
    }

    /// The receipt the status keeps, when this window waits on its command.
    /// Receipts come as events, with what the exchange that brought them had
    /// to say; the status keeps the last one, and nothing else, for a wait
    /// that missed its event or began after it.
    fn status_receipt(&self) -> Option<Settlement> {
        let settlement = self
            .service
            .engine()
            .sync_status()
            .and_then(|s| s.last_focus_settlement.clone())?;
        self.waits
            .borrow()
            .waits_on(settlement.command)
            .then_some(settlement)
    }

    /// Mark a task done. Only completing the current task pulls the head of
    /// Next; either can be undone, from the top bar. A row that has already
    /// gone is not worth an alert.
    fn complete(&self, id: u64) {
        if self.service.store().get(id).is_none() {
            return;
        }
        self.request(|e| e.complete(id));
    }

    /// A refusal or a failure to commit is an error the user must see; a
    /// change that committed but may not be crash-safe is a warning. Both go
    /// to stderr, and over `over` while it shows, or else to the window the
    /// user is looking at. A change sent to the sync server is neither: the
    /// sync line says it is waiting.
    fn report<R>(
        &self,
        result: Result<Submitted<R>, EngineError>,
        over: Option<&gtk::Window>,
    ) -> Answer<R> {
        match result {
            Ok(Submitted::Applied(outcome)) => {
                let (value, warning) = outcome.into_parts();
                if let Some(warning) = warning {
                    let warning = warning.to_string();
                    self.alert_over(over, "Task change saved with a warning", &warning);
                }
                Answer::Done(value)
            }
            Ok(Submitted::Pending(_)) => Answer::Sent,
            Err(EngineError::InvalidArgument(reason)) => {
                self.alert_over(over, "Could not change the task", &reason);
                Answer::Refused
            }
            Err(EngineError::Persistence(error)) => {
                let error = error.to_string();
                self.alert_over(over, "Could not safely save task changes", &error);
                Answer::Refused
            }
        }
    }

    /// Log a problem and tell the user about it.
    fn alert(&self, heading: &str, body: &str) {
        self.alert_over(None, heading, body);
    }

    /// As `alert`, over the window it concerns while that window shows.
    fn alert_over(&self, window: Option<&gtk::Window>, heading: &str, body: &str) {
        crate::complain(format!("{heading}: {body}"));
        match window.filter(|w| w.is_visible()) {
            Some(window) => self.present_alert(window, heading, body),
            None => {
                self.tell(heading, body);
            }
        }
    }

    /// Tell what the server decided about a change this window sent, the
    /// first time either way says so. A refusal is told. An entry it locked
    /// is given back first, so an alert hands the keyboard back to it: then
    /// cleared when its task was added and it still holds what was sent.
    fn settle(&self, settlement: &Settlement) {
        let Some(waiter) = self.waits.borrow_mut().settle(settlement) else {
            return;
        };
        let refusal = match &settlement.outcome {
            ReceiptOutcome::Applied { .. } => None,
            ReceiptOutcome::Rejected { reason } => Some(reason.to_string()),
        };
        match waiter {
            Waiter::Change => {
                if let Some(reason) = refusal {
                    let main = self.main_toplevel();
                    self.alert_over(main.as_ref(), "Shared change was not applied", &reason);
                }
            }
            Waiter::Add {
                entry,
                text,
                focused,
            } => {
                unlock(&entry, focused);
                // Over the window it was typed in, not whichever shows.
                let window = entry.root().and_downcast::<gtk::Window>();
                if let Some(reason) = refusal {
                    self.alert_over(window.as_ref(), "Shared task was not added", &reason);
                } else if entry.text() == text {
                    entry.set_text("");
                    let quick = self.quick.get().filter(|q| q.entry == entry);
                    if let Some(quick) = quick.filter(|q| !q.alerting()) {
                        quick.hide();
                    }
                }
            }
        }
    }

    // ---- sync status ---------------------------------------------------

    /// A line that says how sync stands, kept up to date. Hidden while the
    /// queue is not shared.
    fn sync_label(&self) -> gtk::Label {
        let label = gtk::Label::builder()
            .wrap(true)
            .xalign(0.0)
            .margin_start(12)
            .margin_end(12)
            .margin_top(4)
            .margin_bottom(4)
            .css_classes(["dim-label"])
            .selectable(true)
            .build();
        self.sync_labels.borrow_mut().push(label.downgrade());
        self.update_sync_status();
        label
    }

    /// Whether Now and its timer can be changed: always, standalone.
    fn focus_available(&self) -> bool {
        self.service
            .engine()
            .sync_status()
            .is_none_or(|s| s.focus_available)
    }

    /// Show the sync status wherever it shows, and offer the changes it
    /// allows. The widgets are collected first and changed after, so nothing
    /// is borrowed while GTK runs their handlers.
    fn update_sync_status(&self) {
        let status = self.service.engine().sync_status().cloned();
        let labels: Vec<gtk::Label> = {
            let mut labels = self.sync_labels.borrow_mut();
            labels.retain(|weak| weak.upgrade().is_some());
            labels.iter().filter_map(glib::WeakRef::upgrade).collect()
        };
        let summary = status.as_ref().map(|s| s.summary.as_str());
        for label in labels {
            label.set_visible(summary.is_some());
            label.set_text(summary.unwrap_or(""));
        }
        self.set_focus_controls_enabled(self.focus_available());
        dnd::recheck_hover();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drop GTK is told failed is animated back to where it came from. One
    /// sent to the sync server was taken; only the server's answer is to come.
    #[test]
    fn a_drop_sent_to_the_server_is_taken() {
        assert!(Answer::Done(true).accepted());
        assert!(Answer::Sent.accepted());
        assert!(!Answer::Done(false).accepted(), "a stale row is refused");
        assert!(!Answer::Refused.accepted());
    }

    /// The page names are the words `Show(view)` and the command line accept,
    /// and the names the stack stores its children under. They have to survive
    /// the round trip, and an unknown view has to land somewhere sensible.
    #[test]
    fn page_names_round_trip_and_anything_else_opens_the_queue() {
        for page in [Page::Queue, Page::Board, Page::Settings] {
            assert_eq!(Page::parse(page.name()), page, "{}", page.name());
        }
        for unknown in ["", "Board", "queue ", "nonsense", "add", "toggle"] {
            assert_eq!(Page::parse(unknown), Page::Queue, "{unknown}");
        }
    }
}
