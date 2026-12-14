// Run only on a private bus: dbus-run-session -- gjs -m extension/test/dbus.test.js
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import System from 'system';
import {connectQueue} from '../queue-focus@queuefocus.org/dbus.js';

const loop = new GLib.MainLoop(null, false);
const bus = Gio.DBus.session;
const name = 'org.queuefocus.QueueFocus';
const path = '/org/queuefocus/QueueFocus';
const xml = `<node><interface name="org.queuefocus.QueueFocus1">
<method name="GetState"><arg type="s" direction="out"/></method>
<method name="GetSettings"><arg type="s" direction="out"/></method>
<method name="CompleteCurrent"><arg type="t" direction="out"/><arg type="s" direction="out"/></method>
<method name="Promote"><arg type="t" direction="in"/></method>
<method name="TogglePause"><arg type="b" direction="out"/></method>
<method name="GetProblems"><arg type="s" direction="out"/></method>
<signal name="Changed"><arg type="s"/></signal>
<signal name="SyncStatusChanged"><arg type="s"/></signal>
<signal name="CommandSettled"><arg type="s"/></signal>
<signal name="DurabilityWarning"><arg type="s"/></signal>
<signal name="Problem"><arg type="s"/></signal>
<signal name="Stopping"/>
</interface></node>`;
let completion;
let completionCalls = 0;
let problems = JSON.stringify({problems: []});
// Said once more, as signals, just before the next answer to GetProblems.
let sayBeforeAnswer = null;
// Tell a problem as the service does: with its id, and in the older signal.
function tell(id, message) {
    exported.emit_signal('Problem', new GLib.Variant('(s)', [JSON.stringify({id, message})]));
    exported.emit_signal('DurabilityWarning', new GLib.Variant('(s)', [message]));
}
let title = 'initial';
const snapshot = () => JSON.stringify({current: {id: 1, title}, now: [], side: [], next: [], later: []});
const exported = Gio.DBusExportedObject.wrapJSObject(xml, {
    GetState() { return snapshot(); },
    GetSettings() { return JSON.stringify({show_timer: false}); },
    PromoteAsync(_args, invocation) {
        invocation.return_dbus_error('org.freedesktop.DBus.Error.NoReply', 'Reply lost');
    },
    TogglePauseAsync(_args, invocation) {
        invocation.return_dbus_error('org.queuefocus.Error.Pending',
            'Sent, waiting for confirmation (11111111-1111-4111-8111-111111111111)');
    },
    GetProblemsAsync(_args, invocation) {
        if (sayBeforeAnswer) {
            tell(1, sayBeforeAnswer);
            sayBeforeAnswer = null;
        }
        invocation.return_value(new GLib.Variant('(s)', [problems]));
    },
    CompleteCurrentAsync(_args, invocation) {
        ++completionCalls;
        completion = invocation;
    },
});
exported.export(bus, path);
let ownerId;
let connection;
function check(value, message) { if (!value) throw new Error(message); }
function waitFor(predicate) {
    return new Promise((resolve, reject) => {
        const deadline = GLib.get_monotonic_time() + 5_000_000;
        GLib.timeout_add(GLib.PRIORITY_DEFAULT, 10, () => {
            if (predicate()) {
                resolve();
                return GLib.SOURCE_REMOVE;
            }
            if (GLib.get_monotonic_time() >= deadline) {
                reject(new Error('timed out waiting for D-Bus'));
                return GLib.SOURCE_REMOVE;
            }
            return GLib.SOURCE_CONTINUE;
        });
    });
}
function own(acquired = () => {}) {
    return new Promise(resolve => {
        ownerId = Gio.bus_own_name_on_connection(bus, name, Gio.BusNameOwnerFlags.NONE, () => {
            acquired();
            resolve();
        }, null);
    });
}
let failed = false;
async function run() {
    await own();
    const states = [];
    const settings = [];
    const statuses = [];
    const settlements = [];
    const warnings = [];
    connection = connectQueue({
        state: value => states.push(value),
        settings: value => settings.push(value),
        flash: () => {},
        warning: value => warnings.push(value),
        status: value => statuses.push(value),
        settled: value => settlements.push(value),
    });
    await waitFor(() => states.at(-1)?.current?.title === 'initial' && settings.length);
    check(settings.at(-1).show_timer === false, 'settings round trip');
    title = 'changed';
    exported.emit_signal('Changed', new GLib.Variant('(s)', [snapshot()]));
    await waitFor(() => states.at(-1)?.current?.title === 'changed');

    const outcomes = [];
    connection.request('CompleteCurrent', [], (...args) => outcomes.push(args));
    await waitFor(() => completion !== undefined);
    exported.emit_signal('Stopping', null);
    bus.flush_sync(null);
    Gio.bus_unown_name(ownerId);
    ownerId = null;
    await waitFor(() => outcomes.length === 1 && states.at(-1) === null);
    check(outcomes[0][1]?.message.includes('could be confirmed'), 'interruption reported');
    // What the service says the moment it starts comes before this side has
    // taken it on as the owner, and again just before the first answer to
    // asking it: it is told once, read back from the service.
    const startup = 'found when the service started';
    problems = JSON.stringify({problems: [{id: 1, message: startup}]});
    sayBeforeAnswer = startup;
    await own(() => tell(1, startup));
    await waitFor(() => states.at(-1)?.current?.title === 'changed');
    await waitFor(() => warnings.length > 0);
    completion.return_value(new GLib.Variant('(ts)', [1, 'old completion']));
    bus.flush_sync(null);

    // A subsequent completed round trip lets the obsolete reply drain.
    connection.refresh();
    const count = states.length;
    await waitFor(() => states.length > count);
    check(outcomes.length === 1, 'obsolete completion suppressed');
    check(completionCalls === 1, 'completion never replayed');
    let failure;
    connection.request('Promote', [1], (_result, error) => { failure = error; });
    await waitFor(() => failure !== undefined);
    check(failure.message.includes('result could not be confirmed'), 'uncertain reply explained');
    let pending;
    connection.request('TogglePause', [], (_result, error) => { pending = error; });
    await waitFor(() => pending !== undefined);
    check(pending.pendingCommand === '11111111-1111-4111-8111-111111111111', 'typed Pending keeps command ID');
    const sync = {state: 'online', pending: 1, focus_command: pending.pendingCommand};
    exported.emit_signal('SyncStatusChanged', new GLib.Variant('(s)', [JSON.stringify(sync)]));
    const receipt = {command: pending.pendingCommand, outcome: {status: 'applied', revision: 2}};
    exported.emit_signal('CommandSettled', new GLib.Variant('(s)', [JSON.stringify(receipt)]));
    await waitFor(() => statuses.length && settlements.length);
    check(statuses.at(-1).focus_command === pending.pendingCommand, 'status signal round trip');
    check(settlements.at(-1).command === pending.pendingCommand, 'settlement signal round trip');
    check(sayBeforeAnswer === null, 'a signal came just before the first answer');
    check(warnings.length === 1 && warnings[0] === startup, `startup problem told once: ${JSON.stringify(warnings)}`);
    // Told live, a problem is told at once, and once.
    const live = 'settings could not be written';
    tell(2, live);
    await waitFor(() => warnings.length > 1);
    connection.refresh();
    const read = states.length;
    await waitFor(() => states.length > read);
    check(JSON.stringify(warnings) === JSON.stringify([startup, live]), `live problem told once: ${JSON.stringify(warnings)}`);
    connection.destroy();
    connection.destroy();
    print('D-Bus adapter integration passed: snapshots, signals, owner loss, stale reply, startup problems, cleanup');
}
run().catch(error => {
    failed = true;
    logError(error);
}).finally(() => {
    connection?.destroy();
    if (ownerId !== null && ownerId !== undefined) Gio.bus_unown_name(ownerId);
    exported.unexport();
    loop.quit();
});
loop.run();
if (failed) System.exit(1);
