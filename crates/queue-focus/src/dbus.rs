//! Session-bus API used by the GNOME Shell extension (and anything else).
//! Bus name is the application id; object path /org/queuefocus/QueueFocus.

use crate::app::QfApplication;
use crate::service::SharedService;
use crate::ui::{Page, Ui};
use gtk::prelude::*;
use gtk::{gio, glib};
use qf_core::{Bucket, EngineError, Submitted, Tag};
use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub const PATH: &str = "/org/queuefocus/QueueFocus";
pub const IFACE: &str = "org.queuefocus.QueueFocus1";

const XML: &str = r#"
<node>
  <interface name="org.queuefocus.QueueFocus1">
    <method name="GetState"><arg type="s" name="json" direction="out"/></method>
    <method name="Add">
      <arg type="s" name="text" direction="in"/>
      <arg type="s" name="bucket" direction="in"/>
      <arg type="t" name="id" direction="out"/>
    </method>
    <method name="CompleteCurrent">
      <arg type="t" name="id" direction="out"/>
      <arg type="s" name="title" direction="out"/>
    </method>
    <method name="Complete"><arg type="t" name="id" direction="in"/></method>
    <method name="UndoComplete">
      <arg type="t" name="id" direction="in"/>
      <arg type="b" name="undone" direction="out"/>
    </method>
    <method name="TogglePause"><arg type="b" name="toggled" direction="out"/></method>
    <method name="Promote"><arg type="t" name="id" direction="in"/></method>
    <method name="Remove"><arg type="t" name="id" direction="in"/></method>
    <method name="Move">
      <arg type="t" name="id" direction="in"/>
      <arg type="s" name="bucket" direction="in"/>
      <arg type="i" name="index" direction="in"/>
    </method>
    <method name="SetTag">
      <arg type="t" name="id" direction="in"/>
      <arg type="s" name="tag" direction="in"/>
    </method>
    <method name="Show"><arg type="s" name="view" direction="in"/></method>
    <method name="Hide"/>
    <method name="GetSettings"><arg type="s" name="json" direction="out"/></method>
    <method name="GetProblems"><arg type="s" name="json" direction="out"/></method>
    <method name="SetSettings">
      <arg type="s" name="json" direction="in"/>
      <arg type="s" name="settings" direction="out"/>
    </method>
    <signal name="Changed"><arg type="s" name="json"/></signal>
    <signal name="SyncStatusChanged"><arg type="s" name="json"/></signal>
    <signal name="CommandSettled"><arg type="s" name="json"/></signal>
    <signal name="SettingsChanged"><arg type="s" name="json"/></signal>
    <signal name="Flash"><arg type="s" name="json"/></signal>
    <signal name="DurabilityWarning"><arg type="s" name="message"/></signal>
    <signal name="Problem"><arg type="s" name="json"/></signal>
    <signal name="Stopping"/>
  </interface>
</node>
"#;

const ERR_INVALID_ARGS: &str = "org.queuefocus.Error.InvalidArgs";
pub const ERR_PERSISTENCE: &str = "org.queuefocus.Error.Persistence";
/// More calls came than are kept until the queue is open.
pub const ERR_STARTING: &str = "org.queuefocus.Error.Starting";
/// Not a failure: the change went to the sync server, which decides it. The
/// message carries the command id in parentheses, where clients read it.
const ERR_PENDING: &str = "org.queuefocus.Error.Pending";

/// Export the object on `conn`. Called from `QfApplication::dbus_register`,
/// before the bus name is owned; what it is called for goes to the
/// application, which knows whether the queue is open yet.
pub fn export(
    conn: &gio::DBusConnection,
    app: &QfApplication,
) -> Result<gio::RegistrationId, glib::Error> {
    let node = gio::DBusNodeInfo::for_xml(XML)?;
    let iface = node.lookup_interface(IFACE).expect("interface in XML");
    let app = app.downgrade();
    conn.register_object(PATH, &iface)
        .method_call(move |_conn, _sender, _path, _iface, method, params, inv| {
            let Some(app) = app.upgrade() else {
                return inv.return_dbus_error(ERR_PERSISTENCE, "Queue Focus is stopping.");
            };
            app.dispatch(Call::read(method, &params), inv);
        })
        .build()
}

/// A call as it was read, or what is wrong with its arguments, to be answered
/// once there is a queue to answer from.
pub type ReadCall = Result<Call, &'static str>;

/// A call of one of the interface's methods, its arguments read.
#[derive(Debug, PartialEq)]
pub enum Call {
    GetState,
    Add {
        text: String,
        /// `None` is the engine's choice: Now while it is empty, else the
        /// one the user chose in Settings.
        bucket: Option<Bucket>,
    },
    CompleteCurrent,
    Complete(u64),
    UndoComplete(u64),
    TogglePause,
    Promote(u64),
    Remove(u64),
    Move {
        id: u64,
        bucket: Bucket,
        /// `None` is the end of the bucket.
        index: Option<usize>,
    },
    SetTag {
        id: u64,
        tag: Option<Tag>,
    },
    /// `Show`, by what it is asked to show.
    ShowPage(Page),
    ShowQuickAdd,
    Toggle,
    Hide,
    GetSettings,
    GetProblems,
    /// The patch stays in the message it came in, so that one too long to be
    /// taken is refused without a copy being made of it.
    SetSettings(glib::Variant),
}

impl Call {
    /// Read a call of `method`, or say what is wrong with it. GDBus has held
    /// the method and the types of `params` to the interface above already.
    fn read(method: &str, params: &glib::Variant) -> ReadCall {
        fn args<T: glib::variant::FromVariant>(params: &glib::Variant) -> Result<T, &'static str> {
            params.get().ok_or("wrong arguments")
        }
        let id = || args::<(u64,)>(params).map(|(id,)| id);
        Ok(match method {
            "GetState" => Call::GetState,
            "Add" => {
                let (text, bucket) = args::<(String, String)>(params)?;
                let bucket = Bucket::parse(&bucket);
                Call::Add { text, bucket }
            }
            "CompleteCurrent" => Call::CompleteCurrent,
            "Complete" => Call::Complete(id()?),
            "UndoComplete" => Call::UndoComplete(id()?),
            "TogglePause" => Call::TogglePause,
            "Promote" => Call::Promote(id()?),
            "Remove" => Call::Remove(id()?),
            "Move" => {
                let (id, bucket, index) = args::<(u64, String, i32)>(params)?;
                Call::Move {
                    id,
                    bucket: Bucket::parse(&bucket).ok_or("bad bucket")?,
                    index: usize::try_from(index).ok(),
                }
            }
            "SetTag" => {
                let (id, tag) = args::<(u64, String)>(params)?;
                let tag = match tag.as_str() {
                    "" => None,
                    tag => Some(Tag::parse(tag).ok_or("bad tag")?),
                };
                Call::SetTag { id, tag }
            }
            "Show" => match args::<(String,)>(params)?.0.as_str() {
                "add" => Call::ShowQuickAdd,
                "toggle" => Call::Toggle,
                page => Call::ShowPage(Page::parse(page)),
            },
            "Hide" => Call::Hide,
            "GetSettings" => Call::GetSettings,
            "GetProblems" => Call::GetProblems,
            "SetSettings" => Call::SetSettings(params.try_child_value(0).ok_or("wrong arguments")?),
            _ => return Err("unknown method"),
        })
    }
}

/// The service's side of the session bus: the signals it sends, and the
/// answers to its methods.
pub struct Bus {
    conn: gio::DBusConnection,
    told: RefCell<Told>,
}

/// How long a problem told on the bus is kept for a client to read, and how
/// many are kept at most, the newest. A client that comes later than that,
/// such as a top bar back from a locked screen, does not hear of it; one
/// that lasts is in the sync status, and a window still shows it.
const KEPT_FOR: Duration = Duration::from_secs(60);
const KEPT: usize = 16;

/// The problems told on the bus lately, each with an id that only grows.
#[derive(Default)]
struct Told {
    next: u64,
    recent: VecDeque<(u64, Instant, String)>,
}

impl Told {
    /// Keep `message`, and give the id it is kept under.
    fn keep(&mut self, message: &str) -> u64 {
        self.next += 1;
        self.recent
            .push_back((self.next, Instant::now(), message.to_string()));
        if self.recent.len() > KEPT {
            self.recent.pop_front();
        }
        self.next
    }

    fn json(&mut self, now: Instant) -> String {
        self.recent
            .retain(|(_, at, _)| now.duration_since(*at) < KEPT_FOR);
        let problems: Vec<_> = self
            .recent
            .iter()
            .map(|(id, _, message)| serde_json::json!({"id": id, "message": message}))
            .collect();
        serde_json::json!({ "problems": problems }).to_string()
    }
}

impl Bus {
    pub fn new(conn: gio::DBusConnection) -> Bus {
        Bus {
            conn,
            told: RefCell::default(),
        }
    }

    /// Broadcast what changes in `service` from here on.
    pub fn follow(self: &Rc<Self>, service: &SharedService) {
        let (bus, svc) = (self.clone(), Rc::downgrade(service));
        service.on_status_change(move || {
            if let Some(svc) = svc.upgrade() {
                let json = serde_json::to_string(&svc.engine().sync_status()).expect("sync status");
                bus.emit_json("SyncStatusChanged", &json);
            }
        });
        let bus = self.clone();
        service.on_settled(move |settlement| {
            let json = serde_json::to_string(settlement).expect("settlement");
            bus.emit_json("CommandSettled", &json);
        });
        let (bus, svc) = (self.clone(), Rc::downgrade(service));
        service.on_change(move || {
            if let Some(svc) = svc.upgrade() {
                let json = svc.engine().state_json();
                bus.emit_json("Changed", &json);
            }
        });
        let (bus, svc) = (self.clone(), Rc::downgrade(service));
        service.on_settings_change(move || {
            if let Some(svc) = svc.upgrade() {
                let json = svc.engine().settings_json();
                bus.emit_json("SettingsChanged", &json);
            }
        });
        let bus = self.clone();
        service.set_flash_emitter(move |event| bus.emit_json("Flash", &event.to_json()));
    }

    /// Tell clients the service is exiting because it was asked to, so the
    /// top-bar extension does not mistake the lost bus name for a crash and
    /// start the service again.
    pub fn announce_stopping(&self) {
        // The bus itself may be what went, and took the service with it.
        if self.conn.is_closed() {
            return;
        }
        self.emit("Stopping", None);
        // The process exits right after this; make sure the signal leaves the socket.
        if let Err(e) = self.conn.flush_sync(gio::Cancellable::NONE) {
            crate::complain(format!("flush before exit failed: {e}"));
        }
    }

    /// Tell clients something the service has to say about saving: a change
    /// that committed short of durable storage, or a problem no window was
    /// showing to say. It goes out with the id it is kept under, as `Problem`,
    /// and as `DurabilityWarning` for clients that predate that. It is kept a
    /// while for `GetProblems`, since a client can miss the signal: one that
    /// started the service, or came back to it, is not listening to it yet when
    /// the service says what it found.
    pub fn warn(&self, message: &str) {
        let id = self.told.borrow_mut().keep(message);
        let problem = serde_json::json!({"id": id, "message": message}).to_string();
        self.emit_json("Problem", &problem);
        self.emit("DurabilityWarning", Some(&(message,).to_variant()));
    }

    fn emit_json(&self, signal: &str, json: &str) {
        self.emit(signal, Some(&(json,).to_variant()));
    }

    fn emit(&self, signal: &str, args: Option<&glib::Variant>) {
        if self.conn.is_closed() {
            return;
        }
        if let Err(e) = self.conn.emit_signal(None, PATH, IFACE, signal, args) {
            crate::complain(format!("emit {signal} failed: {e}"));
        }
    }

    /// Do what `call` asks, and answer it. Each method that changes the queue
    /// or the settings is one engine request.
    pub fn answer(
        &self,
        service: &SharedService,
        ui: &Rc<Ui>,
        call: ReadCall,
        inv: gio::DBusMethodInvocation,
    ) {
        let call = match call {
            Ok(call) => call,
            Err(why) => return inv.return_dbus_error(ERR_INVALID_ARGS, why),
        };
        let return_json = |inv: gio::DBusMethodInvocation, json: String| {
            inv.return_value(Some(&(json,).to_variant()))
        };
        let nothing = |()| None;
        match call {
            Call::GetState => return_json(inv, service.engine().state_json()),
            Call::GetSettings => return_json(inv, service.engine().settings_json()),
            Call::GetProblems => return_json(inv, self.told.borrow_mut().json(Instant::now())),
            Call::Add { text, bucket } => {
                let result = service.request(|e| e.add(&text, bucket));
                self.reply(inv, result, |id| Some((id,).to_variant()));
            }
            // Replies with id 0 and an empty title when Now was empty.
            Call::CompleteCurrent => {
                let result = service.complete_current();
                self.reply(inv, result, |done| {
                    let (id, title) = done.map(|t| (t.id, t.title)).unwrap_or_default();
                    Some((id, title).to_variant())
                });
            }
            Call::Complete(id) => self.reply(inv, service.request(|e| e.complete(id)), nothing),
            Call::Promote(id) => self.reply(inv, service.request(|e| e.promote(id)), nothing),
            Call::Remove(id) => self.reply(inv, service.request(|e| e.remove(id)), nothing),
            Call::UndoComplete(id) => {
                let result = service.request(|e| e.undo_complete(id));
                self.reply(inv, result, |undone| Some((undone,).to_variant()));
            }
            // Replies false when there is no running or paused clock to toggle.
            Call::TogglePause => {
                let result = service.request(|e| e.toggle_pause());
                self.reply(inv, result, |toggled| Some((toggled,).to_variant()));
            }
            Call::Move { id, bucket, index } => {
                let result = service.request(|e| e.move_to(id, bucket, index));
                self.reply(inv, result, nothing);
            }
            Call::SetTag { id, tag } => {
                self.reply(inv, service.request(|e| e.set_tag(id, tag)), nothing);
            }
            Call::SetSettings(patch) => {
                let patch = patch.str().unwrap_or_default();
                match service.request(|e| e.set_settings(patch).map(|_| e.settings_json())) {
                    Ok(settings) => return_json(inv, settings),
                    Err(e) => reply_error(inv, e),
                }
            }
            Call::ShowPage(page) => {
                ui.show(page);
                inv.return_value(None);
            }
            Call::ShowQuickAdd => {
                ui.quick_add_dialog();
                inv.return_value(None);
            }
            Call::Toggle => {
                ui.toggle();
                inv.return_value(None);
            }
            Call::Hide => {
                ui.hide();
                inv.return_value(None);
            }
        }
    }

    /// Answer a task request. A refusal is a D-Bus error; a change that committed
    /// with a durability warning still succeeds, and the warning is broadcast
    /// because the caller is the one who should hear about it. A change left with
    /// the sync server can only be told as an error too, one of its own, so that
    /// a caller neither takes it as done nor sends it again.
    fn reply<R>(
        &self,
        inv: gio::DBusMethodInvocation,
        result: Result<Submitted<R>, EngineError>,
        to_reply: impl FnOnce(R) -> Option<glib::Variant>,
    ) {
        match result {
            Ok(Submitted::Pending(command)) => {
                inv.return_dbus_error(ERR_PENDING, &qf_core::pending_message(command))
            }
            Ok(Submitted::Applied(outcome)) => {
                let (value, warning) = outcome.into_parts();
                inv.return_value(to_reply(value).as_ref());
                if let Some(warning) = warning {
                    self.warn(&warning.to_string());
                }
            }
            Err(e) => reply_error(inv, e),
        }
    }
}

fn reply_error(inv: gio::DBusMethodInvocation, error: EngineError) {
    let name = match error {
        EngineError::InvalidArgument(_) => ERR_INVALID_ARGS,
        EngineError::Persistence(_) => ERR_PERSISTENCE,
    };
    inv.return_dbus_error(name, &error.to_string());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(told: &mut Told, now: Instant) -> Vec<(u64, String)> {
        let json: serde_json::Value = serde_json::from_str(&told.json(now)).unwrap();
        json["problems"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p["id"].as_u64().unwrap(),
                    p["message"].as_str().unwrap().into(),
                )
            })
            .collect()
    }

    /// The interface's methods, each with the types of what it is given. GIO
    /// has them, but its bindings do not.
    fn methods() -> impl Iterator<Item = (&'static str, String)> {
        let until = |text: &'static str, end: &str| text.split(end).next().unwrap();
        XML.split("<method name=\"").skip(1).map(move |method| {
            let given = method
                .split("<arg type=\"")
                .skip(1)
                .filter(|arg| until(arg, "/>").contains("direction=\"in\""));
            (
                until(method, "\""),
                given.map(|arg| until(arg, "\"")).collect(),
            )
        })
    }

    /// Every method the interface has is read, from arguments of the types it
    /// gives them, and nothing else is.
    #[test]
    fn every_method_of_the_interface_is_read() {
        let one = (1u64,).to_variant();
        let show = |view: &str| (view,).to_variant();
        let calls = [
            ("GetState", ().to_variant(), Call::GetState),
            (
                "Add",
                ("a #w", "l").to_variant(),
                Call::Add {
                    text: "a #w".into(),
                    bucket: Some(Bucket::Later),
                },
            ),
            // Documented: a bucket there is none of is none named.
            (
                "Add",
                ("a", "bogus").to_variant(),
                Call::Add {
                    text: "a".into(),
                    bucket: None,
                },
            ),
            ("CompleteCurrent", ().to_variant(), Call::CompleteCurrent),
            ("Complete", one.clone(), Call::Complete(1)),
            ("UndoComplete", one.clone(), Call::UndoComplete(1)),
            ("TogglePause", ().to_variant(), Call::TogglePause),
            ("Promote", one.clone(), Call::Promote(1)),
            ("Remove", one, Call::Remove(1)),
            (
                "Move",
                (1u64, "side", 2i32).to_variant(),
                Call::Move {
                    id: 1,
                    bucket: Bucket::Side,
                    index: Some(2),
                },
            ),
            (
                "Move",
                (1u64, "side", -1i32).to_variant(),
                Call::Move {
                    id: 1,
                    bucket: Bucket::Side,
                    index: None,
                },
            ),
            (
                "SetTag",
                (1u64, "p").to_variant(),
                Call::SetTag {
                    id: 1,
                    tag: Some(Tag::Personal),
                },
            ),
            (
                "SetTag",
                (1u64, "").to_variant(),
                Call::SetTag { id: 1, tag: None },
            ),
            ("Show", show("board"), Call::ShowPage(Page::Board)),
            ("Show", show("nonsense"), Call::ShowPage(Page::Queue)),
            ("Show", show("add"), Call::ShowQuickAdd),
            ("Show", show("toggle"), Call::Toggle),
            ("Hide", ().to_variant(), Call::Hide),
            ("GetSettings", ().to_variant(), Call::GetSettings),
            ("GetProblems", ().to_variant(), Call::GetProblems),
            (
                "SetSettings",
                ("{}",).to_variant(),
                Call::SetSettings("{}".to_variant()),
            ),
        ];
        for (method, types) in methods() {
            let mut read = calls.iter().filter(|(name, ..)| *name == method).peekable();
            assert!(read.peek().is_some(), "{method} is not read");
            for (_, params, _) in read {
                assert_eq!(params.type_().as_str(), format!("({types})"), "{method}");
            }
        }
        for (method, params, call) in calls {
            assert_eq!(Call::read(method, &params), Ok(call), "{method}");
        }
        for (method, params, why) in [
            ("Move", (1u64, "bogus", 0i32).to_variant(), "bad bucket"),
            ("Move", (1u64, "", 0i32).to_variant(), "bad bucket"),
            ("SetTag", (1u64, "x").to_variant(), "bad tag"),
            ("Nonsense", ().to_variant(), "unknown method"),
        ] {
            assert_eq!(Call::read(method, &params), Err(why), "{method}");
        }
        assert_eq!(methods().count(), 15);
    }

    /// Problems told on the bus are kept to be read, newest last, for a
    /// minute, and at most sixteen; their ids keep growing as old ones go.
    #[test]
    fn problems_are_kept_a_while_to_be_read() {
        let mut told = Told::default();
        let start = Instant::now();
        told.keep("first");
        told.keep("second");
        assert_eq!(
            read(&mut told, start),
            [(1, "first".into()), (2, "second".into())]
        );
        assert!(
            read(&mut told, Instant::now() + KEPT_FOR).is_empty(),
            "a minute on"
        );
        for n in 0..20 {
            told.keep(&format!("burst {n}"));
        }
        let kept = read(&mut told, Instant::now());
        assert_eq!(kept.len(), KEPT);
        assert_eq!(kept[0].0, 7);
        assert_eq!(kept.last().unwrap(), &(22, "burst 19".into()));
    }
}
