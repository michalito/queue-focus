// What the top bar shows, worked out from what the service said. The panel
// and the menu draw this and decide nothing themselves. Independent of GNOME
// actors, so it is tested on its own.

export const PAUSE_GLYPH = '❚❚';
const NO_TASKS = [];

/** "12m" or "1h02" on the clock. */
function elapsed(seconds) {
    const h = Math.floor(seconds / 3600), m = Math.floor((seconds % 3600) / 60);
    return h > 0 ? `${h}h${String(m).padStart(2, '0')}` : `${m}m`;
}

/**
 * Whether Now and its timer can be changed: always without sync, else as the
 * service says. A service older than this extension does not say; then its
 * own rule applies, which it enforces either way.
 */
function focusAvailable(sync) {
    if (!sync) return true;
    return sync.focus_available ?? (sync.state === 'online' && sync.pending === 0);
}

function panelTitle(state) {
    if (state === undefined) return '…';
    if (state === null) return 'queue-focus';
    return state.current?.title ?? 'no task';
}

/**
 * The completion that can be undone: the task's `id` and `title`, and a `key`
 * of its own, as a shared task can be completed again under the same id.
 */
function undoOffer(sync, completed) {
    // Only the server can offer to undo in a shared queue, and it takes the
    // offer back itself.
    if (!sync) return completed && {key: completed.id, ...completed};
    return sync.undo ? {key: sync.undo.command, id: sync.undo.task, title: sync.undo.title} : null;
}

/**
 * - `state` is the service's, null while there is none and undefined until
 *   that is known;
 * - `showTimer` is whether the panel has the clock, from the app's settings;
 * - `completed` is the completion this device can undo, for a queue of its own;
 * - `now` is the unix time in seconds.
 */
export function view({state, showTimer = true, completed = null, now}) {
    const task = state?.current ?? null;
    const sync = state?.sync ?? null;
    const paused = !!task?.paused_at;
    // A paused task keeps the time it had.
    const seconds = task?.started_at ? Math.max(0, (task.paused_at || now) - task.started_at) : null;
    const time = seconds === null ? null : elapsed(seconds);
    return {
        running: !!state,
        title: panelTitle(state),
        task,
        accent: task?.tag ?? 'none',
        paused,
        // The panel leads with the pause glyph; the card trails it.
        panelClock: time && showTimer ? (paused ? `${PAUSE_GLYPH} ${time}` : time) : null,
        cardClock: time && (paused ? `${time} ${PAUSE_GLYPH}` : time),
        // Seconds until the clocks read differently; null if they never will.
        nextMinute: seconds === null || paused ? null : 60 - seconds % 60,
        // The very list the state has, which tells one that did not change.
        side: state?.side ?? NO_TASKS,
        focusAvailable: focusAvailable(sync),
        // The service's line for sync; an older service only has its message.
        syncLine: sync && (sync.summary ?? sync.message ?? ''),
        undo: undoOffer(sync, completed),
    };
}
