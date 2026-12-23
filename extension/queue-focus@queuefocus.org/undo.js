// The offer to undo a completion made from the top bar, in a queue of this
// device's own. The service keeps the completion until anything else changes
// and says nothing of it, so how long to offer it is decided here. A shared
// queue's offer is the server's: it is in the sync status, and not here.
// Independent of GNOME actors, so it is tested on its own.

/** How long a completion can be undone from here. */
const OFFER_MS = 8000;

export class UndoOffer {
    /** `expired` is told when an offer runs out, and of no other end. */
    constructor(timers, expired) {
        this._timers = timers;
        this._expired = expired;
        this._timer = null;
        this._task = null;
    }

    /** The completed task on offer, as `{id, title}`, or null. */
    get task() { return this._task; }

    /** Only the latest completion can be undone, so it takes the offer over. */
    make(task) {
        this.end();
        this._task = task;
        this._timer = this._timers.schedule(OFFER_MS, () => {
            this._timer = null;
            this._task = null;
            this._expired();
        });
    }

    /** It was taken, or the queue changed again and the service would refuse. */
    end() {
        if (this._timer !== null) this._timers.cancel(this._timer);
        this._timer = null;
        this._task = null;
    }
}
