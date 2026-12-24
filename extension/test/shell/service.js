// Stands in for the Queue Focus service on the test's private bus: a queue
// that answers as the real one does, and says what the test asks it to.
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';

const BUS_NAME = 'org.queuefocus.QueueFocus';
const OBJ_PATH = '/org/queuefocus/QueueFocus';
const IFACE_XML = `<node><interface name="org.queuefocus.QueueFocus1">
<method name="GetState"><arg type="s" direction="out"/></method>
<method name="GetSettings"><arg type="s" direction="out"/></method>
<method name="GetProblems"><arg type="s" direction="out"/></method>
<method name="Add"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="t" direction="out"/></method>
<method name="CompleteCurrent"><arg type="t" direction="out"/><arg type="s" direction="out"/></method>
<method name="Complete"><arg type="t" direction="in"/></method>
<method name="UndoComplete"><arg type="t" direction="in"/><arg type="b" direction="out"/></method>
<method name="TogglePause"><arg type="b" direction="out"/></method>
<method name="Promote"><arg type="t" direction="in"/></method>
<method name="Show"><arg type="s" direction="in"/></method>
<signal name="Changed"><arg type="s"/></signal>
<signal name="SyncStatusChanged"><arg type="s"/></signal>
<signal name="CommandSettled"><arg type="s"/></signal>
<signal name="SettingsChanged"><arg type="s"/></signal>
<signal name="Flash"><arg type="s"/></signal>
<signal name="Stopping"/>
</interface></node>`;

export const unixNow = () => Math.floor(Date.now() / 1000);

/** Just enough of the service's queue to answer the top bar's requests. */
class Queue {
    constructor() {
        this.tasks = [];
        this.nextId = 1;
        this.undo = null;
    }

    add(title, bucket, tag = null) {
        const id = this.nextId++;
        this.tasks.push({id, title, tag, bucket, started_at: null, paused_at: null});
        if (bucket === 'now') this.promote(id);
        this._normalize();
        return id;
    }

    get current() { return this.tasks.find(t => t.bucket === 'now') ?? null; }

    list(bucket) { return this.tasks.filter(t => t.bucket === bucket); }

    complete(id) {
        const index = this.tasks.findIndex(t => t.id === id);
        if (index < 0) return null;
        const [task] = this.tasks.splice(index, 1);
        let pulled = null;
        if (task.bucket === 'now') {
            pulled = this.tasks.find(t => t.bucket === 'next') ?? null;
            if (pulled) pulled.bucket = 'now';
        }
        this._normalize();
        this.undo = {task, index, pulled: pulled?.id ?? null};
        return task;
    }

    undoComplete(id) {
        if (this.undo?.task.id !== id) return false;
        const {task, index, pulled} = this.undo;
        this.undo = null;
        if (pulled) this.tasks.find(t => t.id === pulled).bucket = 'next';
        this.tasks.splice(Math.min(index, this.tasks.length), 0, task);
        this._normalize();
        return true;
    }

    /** Now holds one task: the one it replaces steps back to the front of Next. */
    promote(id) {
        const task = this.tasks.find(t => t.id === id);
        if (!task) return false;
        const was = this.tasks.find(t => t.bucket === 'now' && t !== task);
        task.bucket = 'now';
        if (was) {
            was.bucket = 'next';
            // Ahead of everything stored, so it leads Next.
            this.tasks = [was, ...this.tasks.filter(t => t !== was)];
        }
        this._normalize();
        return true;
    }

    togglePause() {
        const cur = this.current;
        if (!cur?.started_at) return false;
        if (cur.paused_at) {
            cur.started_at += unixNow() - cur.paused_at;
            cur.paused_at = null;
        } else {
            cur.paused_at = unixNow();
        }
        return true;
    }

    /** Only the current task carries a clock, as in the service. */
    _normalize() {
        const cur = this.current;
        for (const t of this.tasks) {
            if (t === cur) {
                t.started_at ??= unixNow();
            } else {
                t.started_at = null;
                t.paused_at = null;
            }
        }
    }
}

const text = value => new GLib.Variant('(s)', [value]);

export class Service {
    constructor() {
        this.queue = new Queue();
        this.settings = {show_timer: false};
        // The sync status, for a shared queue.
        this.sync = undefined;
        // Every request but the reads and Add, as `{name, args}`, in order.
        this.calls = [];
        // Each Add waits here, as `{text, bucket}`, until the test answers it.
        this.adds = [];
        // Method → what to answer it with instead of doing it: a failure's
        // message, or the id of the command it is sent to the server as.
        this.failing = new Map();
        this.pending = new Map();
        this._bus = Gio.DBus.session;
        this._ownerId = 0;
        const doing = (name, act) => (args, invocation) => this._answer(name, args, invocation, act);
        this._exported = Gio.DBusExportedObject.wrapJSObject(IFACE_XML, {
            GetState: () => this._snapshot(),
            GetSettings: () => JSON.stringify(this.settings),
            GetProblems: () => JSON.stringify({problems: []}),
            AddAsync: ([title, bucket], invocation) => this.adds.push({text: title, bucket, invocation}),
            CompleteCurrentAsync: doing('CompleteCurrent', () => {
                const done = this.queue.current && this.queue.complete(this.queue.current.id);
                return new GLib.Variant('(ts)', done ? [done.id, done.title] : [0, '']);
            }),
            CompleteAsync: doing('Complete', id => {
                this.queue.complete(id);
                return null;
            }),
            UndoCompleteAsync: doing('UndoComplete', id => new GLib.Variant('(b)', [this.queue.undoComplete(id)])),
            TogglePauseAsync: doing('TogglePause', () => new GLib.Variant('(b)', [this.queue.togglePause()])),
            PromoteAsync: doing('Promote', id => {
                this.queue.promote(id);
                return null;
            }),
            ShowAsync: doing('Show', () => null),
        });
        this._exported.export(this._bus, OBJ_PATH);
    }

    called(name) { return this.calls.filter(c => c.name === name); }

    // ---- on and off the bus -------------------------------------------------

    start() {
        return new Promise(resolve => {
            this._ownerId = Gio.bus_own_name_on_connection(this._bus, BUS_NAME,
                Gio.BusNameOwnerFlags.NONE, resolve, null);
        });
    }

    /** Leave the bus: as a crash does, or saying so first. */
    stop({announced = false} = {}) {
        if (announced) this._emit('Stopping', null);
        this._bus.flush_sync(null);
        Gio.bus_unown_name(this._ownerId);
        this._ownerId = 0;
    }

    destroy() {
        if (this._ownerId) this.stop();
        this._exported.unexport();
    }

    // ---- what it says -------------------------------------------------------

    changed() { this._emit('Changed', text(this._snapshot())); }

    changeSettings(settings) {
        this.settings = settings;
        this._emit('SettingsChanged', text(JSON.stringify(settings)));
    }

    /** A shared queue's sync status: in step, but for what `status` says. */
    syncChanged(status = {}) {
        this.sync = {
            state: 'online', pending: 0, summary: 'Synced', focus_available: true, focus_command: null,
            recovery_items: 0, undo: null, last_focus_settlement: null, ...status,
        };
        this._emit('SyncStatusChanged', text(JSON.stringify(this.sync)));
    }

    /** The status while the server decides `command`. */
    syncWaiting(command) {
        this.syncChanged({pending: 1, summary: 'Sent, waiting for confirmation…',
            focus_available: false, focus_command: command});
    }

    settled(settlement) { this._emit('CommandSettled', text(JSON.stringify(settlement))); }

    flash(event) { this._emit('Flash', text(JSON.stringify(event))); }

    /**
     * Answer the `index`th Add: add its task, or send it to the server as
     * `command`, as the service does with one for a shared Now and no other.
     */
    answerAdd(index, command = null) {
        const {text: draft, bucket, invocation} = this.adds[index];
        const [, bang, title, marker] = draft.match(/^(!?)(.*?)(?: @(next|later|side))?$/);
        // Only a queue of this device's own puts a task in an empty Now unasked.
        const target = bang ? 'now' : marker || bucket || (this.queue.current || this.sync ? 'next' : 'now');
        if (command) {
            if (!this.sync || !bang) throw new Error(`"${draft}" is not for the server to decide`);
            invocation.return_dbus_error('org.queuefocus.Error.Pending', pendingMessage(command));
            return;
        }
        const id = this.queue.add(title, target);
        this.changed();
        invocation.return_value(new GLib.Variant('(t)', [id]));
    }

    _answer(name, args, invocation, act) {
        this.calls.push({name, args});
        if (this.failing.has(name)) {
            invocation.return_dbus_error('org.queuefocus.Error.Persistence', this.failing.get(name));
        } else if (this.pending.has(name)) {
            invocation.return_dbus_error('org.queuefocus.Error.Pending', pendingMessage(this.pending.get(name)));
        } else {
            // The service says what changed before it answers.
            const before = this._snapshot();
            const result = act(...args.map(arg => typeof arg === 'string' ? arg : Number(arg)));
            if (this._snapshot() !== before) this.changed();
            invocation.return_value(result);
        }
    }

    _snapshot() {
        const q = this.queue;
        return JSON.stringify({
            current: q.current, now: q.list('now'), side: q.list('side'), next: q.list('next'), later: q.list('later'),
            sync: this.sync,
        });
    }

    _emit(name, args) { this._exported.emit_signal(name, args); }
}

const pendingMessage = command => `Sent, waiting for confirmation (${command})`;
