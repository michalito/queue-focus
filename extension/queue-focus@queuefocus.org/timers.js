// One-shot timers on the shell's main loop, in the form the modules that know
// nothing of GNOME take them, so that tests can drive those by hand.
import GLib from 'gi://GLib';

/** Call `callback` once, `ms` from now, unless the returned id is cancelled. */
export function schedule(ms, callback) {
    return GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
        callback();
        return GLib.SOURCE_REMOVE;
    });
}

export function cancel(id) {
    GLib.source_remove(id);
}
