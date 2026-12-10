//! Session-bus API used by the GNOME Shell extension (and anything else).
//! Bus name is the application id; object path /org/queuefocus/QueueFocus.

use crate::service::SharedService;
use crate::ui::{Page, Ui};
use adw::prelude::*;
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
const ERR_PERSISTENCE: &str = "org.queuefocus.Error.Persistence";
/// Not a failure: the change went to the sync server, which decides it. The
/// message carries the command id in parentheses, where clients read it.
const ERR_PENDING: &str = "org.queuefocus.Error.Pending";

/// Export the object on `conn` and start broadcasting changes.
/// Called from `QfApplication::dbus_register`, i.e. before the bus name is owned.
pub fn export(
    conn: &gio::DBusConnection,
    app: &crate::app::QfApplication,
) -> Result<gio::RegistrationId, glib::Error> {
    let node = gio::DBusNodeInfo::for_xml(XML)?;
    let iface = node.lookup_interface(IFACE).expect("interface in XML");
    let app = app.downgrade();
    conn.register_object(PATH, &iface)
        .method_call(move |conn, _sender, _path, _iface, method, params, inv| {
            if let Some(app) = app.upgrade() {
                app.dispatch(conn, method, params, inv);
            } else {
                inv.return_dbus_error(ERR_PERSISTENCE, "Queue Focus is stopping.");
            }
        })
        .build()
}

/// Attach listeners only after primary-instance startup acquired the data lock.
pub fn attach(conn: &gio::DBusConnection, service: &SharedService) {
    let svc = Rc::downgrade(service);
    let changed_conn = conn.clone();
    service.on_status_change(move || {
        if let Some(svc) = svc.upgrade() {
            let json = serde_json::to_string(&svc.engine().sync_status()).expect("sync status");
            emit(
                &changed_conn,
                "SyncStatusChanged",
                Some(&(json,).to_variant()),
            );
        }
    });
    let settled_conn = conn.clone();
    service.on_settled(move |settlement| {
        let json = serde_json::to_string(settlement).expect("settlement");
        emit(&settled_conn, "CommandSettled", Some(&(json,).to_variant()));
    });
    let svc = Rc::downgrade(service);
    let changed_conn = conn.clone();
    service.on_change(move || {
        if let Some(svc) = svc.upgrade() {
            let json = svc.engine().state_json();
            emit(&changed_conn, "Changed", Some(&(json,).to_variant()));
        }
    });

    let svc = Rc::downgrade(service);
    let changed_conn = conn.clone();
    service.on_settings_change(move || {
        if let Some(svc) = svc.upgrade() {
            let json = svc.engine().settings_json();
            emit(
                &changed_conn,
                "SettingsChanged",
                Some(&(json,).to_variant()),
            );
        }
    });

    let flash_conn = conn.clone();
    service.set_flash_emitter(move |event| {
        emit(&flash_conn, "Flash", Some(&(event.to_json(),).to_variant()));
    });
}

/// Tell clients the service is exiting because it was asked to, so the
/// top-bar extension does not mistake the lost bus name for a crash and
/// start the service again.
pub fn announce_stopping(conn: &gio::DBusConnection) {
    emit(conn, "Stopping", None);
    // The process exits right after this; make sure the signal leaves the socket.
    if let Err(e) = conn.flush_sync(gio::Cancellable::NONE) {
        eprintln!("queue-focus: flush before exit failed: {e}");
    }
}

/// Tell clients something the service has to say about saving: a change
/// that committed short of durable storage, or a problem no window was
/// showing to say. It goes out with the id it is kept under, as `Problem`,
/// and as `DurabilityWarning` for clients that predate that. It is kept a
/// while for `GetProblems`, since a client can miss the signal: one that
/// started the service, or came back to it, is not listening to it yet when
/// the service says what it found.
pub fn warn(conn: &gio::DBusConnection, message: &str) {
    let id = TOLD.with(|told| told.borrow_mut().keep(message));
    let problem = serde_json::json!({"id": id, "message": message}).to_string();
    emit(conn, "Problem", Some(&(problem,).to_variant()));
    emit(conn, "DurabilityWarning", Some(&(message,).to_variant()));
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

thread_local! {
    static TOLD: RefCell<Told> = RefCell::default();
}

fn emit(conn: &gio::DBusConnection, signal: &str, args: Option<&glib::Variant>) {
    if conn.is_closed() {
        return;
    }
    if let Err(e) = conn.emit_signal(None, PATH, IFACE, signal, args) {
        eprintln!("queue-focus: emit {signal} failed: {e}");
    }
}

/// Each method is one engine request. Only the argument parsing and the reply
/// are D-Bus's.
pub(crate) fn handle(
    conn: &gio::DBusConnection,
    service: &SharedService,
    ui: &Rc<Ui>,
    method: &str,
    params: glib::Variant,
    inv: gio::DBusMethodInvocation,
) {
    let bad = |inv: gio::DBusMethodInvocation, msg: &str| {
        inv.return_dbus_error(ERR_INVALID_ARGS, msg);
    };
    match method {
        "GetState" => {
            let json = service.engine().state_json();
            inv.return_value(Some(&(json,).to_variant()))
        }
        "Add" => {
            let Some((text, bucket)) = params.get::<(String, String)>() else {
                return bad(inv, "expected (ss)");
            };
            // An unnamed bucket is the engine's choice: Now while it is empty,
            // else the one the user chose in Settings.
            let result = service.request(|e| e.add(&text, Bucket::parse(&bucket)));
            reply(conn, inv, result, |id| Some((id,).to_variant()));
        }
        // Replies with id 0 and an empty title when Now was empty.
        "CompleteCurrent" => {
            let result = service.request(|e| e.complete_current());
            reply(conn, inv, result, |done| {
                let (id, title) = done.map(|t| (t.id, t.title)).unwrap_or_default();
                Some((id, title).to_variant())
            });
        }
        "Complete" | "Promote" | "Remove" => {
            let Some((id,)) = params.get::<(u64,)>() else {
                return bad(inv, "expected (t)");
            };
            let result = service.request(|e| match method {
                "Complete" => e.complete(id),
                "Promote" => e.promote(id),
                _ => e.remove(id),
            });
            reply(conn, inv, result, |()| None);
        }
        "UndoComplete" => {
            let Some((id,)) = params.get::<(u64,)>() else {
                return bad(inv, "expected (t)");
            };
            let result = service.request(|e| e.undo_complete(id));
            reply(conn, inv, result, |undone| Some((undone,).to_variant()));
        }
        // Replies false when there is no running or paused clock to toggle.
        "TogglePause" => {
            let result = service.request(|e| e.toggle_pause());
            reply(conn, inv, result, |toggled| Some((toggled,).to_variant()));
        }
        "Move" => {
            let Some((id, bucket, index)) = params.get::<(u64, String, i32)>() else {
                return bad(inv, "expected (tsi)");
            };
            let Some(bucket) = Bucket::parse(&bucket) else {
                return bad(inv, "bad bucket");
            };
            // A negative index is the end of the bucket.
            let index = usize::try_from(index).ok();
            let result = service.request(|e| e.move_to(id, bucket, index));
            reply(conn, inv, result, |()| None);
        }
        "SetTag" => {
            let Some((id, tag)) = params.get::<(u64, String)>() else {
                return bad(inv, "expected (ts)");
            };
            let tag = if tag.is_empty() {
                None
            } else {
                match Tag::parse(&tag) {
                    Some(t) => Some(t),
                    None => return bad(inv, "bad tag"),
                }
            };
            let result = service.request(|e| e.set_tag(id, tag));
            reply(conn, inv, result, |()| None);
        }
        "Show" => {
            let Some((view,)) = params.get::<(String,)>() else {
                return bad(inv, "expected (s)");
            };
            match view.as_str() {
                "add" => ui.quick_add_dialog(),
                "toggle" => ui.toggle(),
                v => ui.show(Page::parse(v)),
            }
            inv.return_value(None);
        }
        "Hide" => {
            ui.hide();
            inv.return_value(None);
        }
        "GetSettings" => {
            let json = service.engine().settings_json();
            inv.return_value(Some(&(json,).to_variant()))
        }
        "GetProblems" => {
            let json = TOLD.with(|told| told.borrow_mut().json(Instant::now()));
            inv.return_value(Some(&(json,).to_variant()))
        }
        "SetSettings" => {
            // GDBus validates this against the introspection signature before
            // dispatch. Borrow the string so an oversized call is rejected
            // without first copying its entire body into a Rust String.
            let Some(json_arg) = params.try_child_value(0) else {
                return bad(inv, "expected (s)");
            };
            let Some(json) = json_arg.str() else {
                return bad(inv, "expected (s)");
            };
            match service.request(|e| e.set_settings(json).map(|_| e.settings_json())) {
                Ok(settings) => inv.return_value(Some(&(settings,).to_variant())),
                Err(e) => reply_error(inv, e),
            }
        }
        _ => inv.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", "unknown method"),
    }
}

/// Answer a task request. A refusal is a D-Bus error; a change that committed
/// with a durability warning still succeeds, and the warning is broadcast
/// because the caller is the one who should hear about it. A change left with
/// the sync server can only be told as an error too, one of its own, so that
/// a caller neither takes it as done nor sends it again.
fn reply<R>(
    conn: &gio::DBusConnection,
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
                warn(conn, &warning.to_string());
            }
        }
        Err(e) => reply_error(inv, e),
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
