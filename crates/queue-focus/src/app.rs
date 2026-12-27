//! The running service as an application: how it starts, what reaches it, and
//! how it stops.
//!
//! GApplication owns the bus name before it says so with `startup`, and only
//! then is the queue opened. So the service can be called before it can
//! answer, and by callers who must be told if it never will: a call that
//! comes early waits for the queue, and one that cannot be answered is told
//! why. That is what the subclass is for: our own object goes on the bus in
//! `dbus_register`, before the name is owned, so not even the call that
//! activated the service is lost.

use crate::cli::Status;
use crate::commands;
use crate::dbus::{self, Bus};
use crate::service::{Service, SharedService};
use crate::ui::{self, Page, Ui};
use crate::wait::Waiters;
use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};
use std::cell::{OnceCell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// How many calls wait for the queue to open before the next is turned away.
const MAX_EARLY_CALLS: usize = 64;

/// How long a service that cannot open the queue stays to say why. Whoever
/// started it hears that it owns its name, and only then asks it for anything.
const FAILED_LINGER: Duration = Duration::from_secs(1);

/// A D-Bus call that came before the queue was open.
struct EarlyCall {
    method: String,
    params: glib::Variant,
    invocation: gio::DBusMethodInvocation,
}

/// How far the service has come.
enum Stage {
    /// It owns its name, or is about to, and has not opened the queue yet.
    Starting(Vec<EarlyCall>),
    Open(Rc<Open>),
    /// The queue could not be opened, and this is why. The process ends soon.
    Failed(String),
}

impl Default for Stage {
    fn default() -> Self {
        Stage::Starting(Vec::new())
    }
}

/// What a service with its queue open works with.
pub struct Open {
    pub service: SharedService,
    pub ui: Rc<Ui>,
    pub waiters: Rc<Waiters>,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct QfApplication {
        pub(super) stage: RefCell<Stage>,
        /// Our object on the session bus; none without a bus.
        pub(super) bus: OnceCell<Rc<Bus>>,
        registration: RefCell<Option<gio::RegistrationId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for QfApplication {
        const NAME: &'static str = "QfApplication";
        type Type = super::QfApplication;
        type ParentType = adw::Application;
    }

    impl ObjectImpl for QfApplication {}

    impl ApplicationImpl for QfApplication {
        fn dbus_register(
            &self,
            connection: &gio::DBusConnection,
            object_path: &str,
        ) -> Result<(), glib::Error> {
            self.parent_dbus_register(connection, object_path)?;
            let id = dbus::export(connection, &self.obj())?;
            self.registration.replace(Some(id));
            let _ = self.bus.set(Rc::new(Bus::new(connection.clone())));
            Ok(())
        }

        fn dbus_unregister(&self, connection: &gio::DBusConnection, object_path: &str) {
            if let Some(id) = self.registration.take() {
                let _ = connection.unregister_object(id);
            }
            if let Stage::Starting(early) = &mut *self.stage.borrow_mut() {
                for call in early.drain(..) {
                    call.invocation.return_dbus_error(
                        dbus::ERR_PERSISTENCE,
                        "Queue Focus stopped before startup completed.",
                    );
                }
            }
            self.parent_dbus_unregister(connection, object_path);
        }

        /// Emitted only in the process that owns the name: the service.
        fn startup(&self) {
            self.parent_startup();
            let app = self.obj();
            // Keep running with no windows, so the top bar always has a
            // service, and with no queue, for as long as it takes to say so.
            std::mem::forget(app.hold());
            app.stop_on_signals();
            if let Err(error) = app.open() {
                app.fail(error);
            }
        }

        fn activate(&self) {
            if let Some(open) = self.obj().opened() {
                open.ui.show(Page::Queue);
            }
        }

        fn command_line(&self, line: &gio::ApplicationCommandLine) -> glib::ExitCode {
            if let Some(open) = self.obj().opened() {
                return commands::run(&self.obj(), &open, line).into();
            }
            // The service's own command line had this on stderr already.
            if let Stage::Failed(error) = &*self.stage.borrow() {
                if line.is_remote() {
                    line.printerr_literal(&format!("queue-focus: {error}\n"));
                }
            }
            Status::Failed.into()
        }

        fn shutdown(&self) {
            if let Some(open) = self.obj().opened() {
                open.waiters.abandon();
            }
            self.parent_shutdown();
        }
    }

    impl GtkApplicationImpl for QfApplication {}
    impl AdwApplicationImpl for QfApplication {}
}

glib::wrapper! {
    pub struct QfApplication(ObjectSubclass<imp::QfApplication>)
        @extends adw::Application, gtk::Application, gio::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

/// Be the service, until it is told to stop. Where one runs already, there
/// is nothing left to do.
pub fn serve() -> glib::ExitCode {
    let app: QfApplication = glib::Object::builder()
        .property("application-id", crate::APP_ID)
        .property("flags", gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let code = app.run_with_args(&["queue-focus", "service"]);
    // GApplication forgets what its own command line came to once it has run
    // for a while, as one that could not open the queue has.
    let failed = matches!(&*app.imp().stage.borrow(), Stage::Failed(_));
    if failed {
        Status::Failed.into()
    } else {
        code
    }
}

/// How what the service has to say reaches the user. The service usually
/// runs with no window at all, and says each problem once: a window shown
/// later still shows it, and meanwhile it goes on the bus too, to the top
/// bar, which is where a user with no window open looks.
fn teller(ui: &Rc<Ui>, bus: Option<Rc<Bus>>) -> impl Fn(&str, &str) {
    let ui = Rc::downgrade(ui);
    move |heading, message| {
        let shown = ui.upgrade().is_some_and(|ui| ui.tell(heading, message));
        if let Some(bus) = bus.as_ref().filter(|_| !shown) {
            bus.warn(message);
        }
    }
}

/// Tell the user each problem the service reports, as `teller` does.
pub(crate) fn listen_for_problems(service: &SharedService, ui: &Rc<Ui>, bus: Option<Rc<Bus>>) {
    let tell = teller(ui, bus);
    service.on_problem(move |message| tell("Queue Focus needs attention", message));
}

impl QfApplication {
    /// The open queue and what goes with it, once there is one.
    fn opened(&self) -> Option<Rc<Open>> {
        match &*self.imp().stage.borrow() {
            Stage::Open(open) => Some(open.clone()),
            Stage::Starting(_) | Stage::Failed(_) => None,
        }
    }

    pub fn bus(&self) -> Option<Rc<Bus>> {
        self.imp().bus.get().cloned()
    }

    /// Open the queue, and answer the calls that waited for it.
    fn open(&self) -> Result<(), String> {
        let (service, warning) = Service::open().map_err(|error| error.to_string())?;
        ui::load_css();
        ui::apply_theme(service.settings().theme);
        gtk::Window::set_default_icon_name(crate::APP_ID);
        let ui = Ui::new(self.clone().upcast(), service.clone());
        let bus = self.bus();
        if let Some(bus) = &bus {
            bus.follow(&service);
        }
        listen_for_problems(&service, &ui, bus.clone());
        if let Some(warning) = warning {
            eprintln!("queue-focus: {warning}");
            teller(&ui, bus)("Could not load your settings", &warning);
        }
        let open = Rc::new(Open {
            waiters: Waiters::listen(&service),
            service,
            ui,
        });
        for call in self.enter(Stage::Open(open.clone())) {
            self.answer(&open, &call.method, call.params, call.invocation);
        }
        // Writes changed settings and keeps the reminder's schedule.
        open.service.run_on_main_loop();
        Ok(())
    }

    /// The queue cannot be opened. Say so here and to every caller, those
    /// who waited and those who come while the process is still there, and
    /// then end it.
    fn fail(&self, error: String) {
        eprintln!("queue-focus: {error}; refusing to start to protect the task file");
        for call in self.enter(Stage::Failed(error.clone())) {
            call.invocation
                .return_dbus_error(dbus::ERR_PERSISTENCE, &error);
        }
        let app = self.downgrade();
        glib::timeout_add_local_once(FAILED_LINGER, move || {
            if let Some(app) = app.upgrade() {
                app.quit();
            }
        });
    }

    /// Leave `Starting`, handing back the calls that waited in it.
    fn enter(&self, stage: Stage) -> Vec<EarlyCall> {
        match self.imp().stage.replace(stage) {
            Stage::Starting(early) => early,
            Stage::Open(_) | Stage::Failed(_) => Vec::new(),
        }
    }

    /// A call on our object: answered, kept until the queue is open, or told
    /// why it cannot be.
    pub fn dispatch(
        &self,
        method: &str,
        params: glib::Variant,
        invocation: gio::DBusMethodInvocation,
    ) {
        if let Some(open) = self.opened() {
            return self.answer(&open, method, params, invocation);
        }
        match &mut *self.imp().stage.borrow_mut() {
            Stage::Starting(early) if early.len() < MAX_EARLY_CALLS => early.push(EarlyCall {
                method: method.into(),
                params,
                invocation,
            }),
            Stage::Failed(error) => invocation.return_dbus_error(dbus::ERR_PERSISTENCE, error),
            Stage::Starting(_) | Stage::Open(_) => invocation.return_dbus_error(
                dbus::ERR_STARTING,
                "Queue Focus is starting; retry this request shortly.",
            ),
        }
    }

    fn answer(
        &self,
        open: &Open,
        method: &str,
        params: glib::Variant,
        invocation: gio::DBusMethodInvocation,
    ) {
        let bus = self.bus().expect("a call came over the bus");
        bus.handle(&open.service, &open.ui, method, params, invocation);
    }

    /// Stop the service, because it was asked to: the one way it ends. The
    /// settings not written yet are written while there is still someone to
    /// tell what went wrong: whoever asked, who gets it back, and the top
    /// bar. A window would close before it was read.
    pub fn stop(&self) -> Option<String> {
        let problem = self.opened().and_then(|open| open.service.write_settings());
        let bus = self.bus();
        if let Some(problem) = &problem {
            eprintln!("queue-focus: {problem}");
            if let Some(bus) = &bus {
                bus.warn(problem);
            }
        }
        if let Some(bus) = &bus {
            bus.announce_stopping();
        }
        self.quit();
        problem
    }

    /// A signal to end is a request to stop, not a crash: a session logging
    /// out, `kill`, Ctrl+C on a service run in a terminal, and GDBus itself
    /// once the session bus has gone. Each is taken once, so a second one
    /// ends a process that is slow to stop.
    fn stop_on_signals(&self) {
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            let app = self.downgrade();
            glib_unix::unix_signal_add_local(signal, move || {
                if let Some(app) = app.upgrade() {
                    app.stop();
                }
                glib::ControlFlow::Break
            });
        }
    }
}
