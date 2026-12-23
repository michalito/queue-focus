// Changes to Now and its timer sent from here, which the sync server decides.
// Each waits for its receipt, which comes as an event and in the sync status,
// which keeps the last one and repeats it with every change after. The first
// receipt for a command settles it, whichever way it comes, so each is told
// once; another client's receipts settle nothing here. Independent of GNOME
// actors, so it is tested on its own.

export class FocusCommands {
    /**
     * `observers.settled(what, settlement)` is told each command's receipt;
     * `observers.lost(what)` is told of a command whose receipt can no longer
     * be known. `what` is what the sender gave with the command, to tell of it
     * by. Commands outlive whoever tells of them, so it holds nothing that
     * goes with an indicator: see `detach`.
     */
    constructor(observers = null) {
        this._observers = observers;
        this._waiting = new Map();
        this._lastSync = null;
        this._reconnected = false;
        // Receipts that came with nobody to tell, kept for whoever comes next.
        this._untold = [];
    }

    /**
     * Tell `observers` from now on. What was sent before they came may have
     * been decided meanwhile, unheard, so the next status is taken as one
     * from a service that took over.
     */
    attach(observers) {
        this._observers = observers;
        this._reconnected = true;
    }

    /** Keep waiting with nobody to tell: whoever told of them is going. */
    detach() {
        this._observers = null;
    }

    /** What each change sent and not yet told of was, for whoever comes next. */
    get untold() {
        return [...this._waiting.values(), ...this._untold.map(([what]) => what)];
    }

    /**
     * Wait on `command`, sent for `what`. The receipt may have come before
     * the answer that named the command, so the last status is asked too.
     */
    sent(command, what) {
        this._waiting.set(command, what);
        this.settle(this._lastSync?.last_focus_settlement);
    }

    /** A receipt: the first for a command sent from here settles it. */
    settle(settlement) {
        const what = this._waiting.get(settlement?.command);
        if (what === undefined) return;
        this._waiting.delete(settlement.command);
        if (this._observers) this._observers.settled(what, settlement);
        else this._untold.push([what, settlement]);
    }

    /**
     * The sync status, null when the queue is not shared. Its last receipt
     * settles a command whose event was missed. The first status from a
     * service that took over says what it still waits on, and a command it
     * neither waits on nor last decided was decided unseen, and another
     * receipt has taken its place since.
     */
    status(sync) {
        // Asked again by a command named after this, whose answer came late.
        this._lastSync = sync;
        // A status comes to whoever is telling now, who tells what was
        // settled while nobody was.
        if (this._observers) {
            for (const [what, settlement] of this._untold.splice(0)) this._observers.settled(what, settlement);
        }
        if (!sync) {
            // The device left the shared queue: no receipt will ever come.
            this._lose();
            return;
        }
        this.settle(sync.last_focus_settlement);
        if (!this._reconnected) return;
        this._reconnected = false;
        // A service older than this extension does not say what it waits on.
        if ('focus_command' in sync) this._lose(sync.focus_command);
    }

    /** Let go of every command but the one the service still waits on. */
    _lose(waitedOn = null) {
        for (const [command, what] of [...this._waiting]) {
            if (command === waitedOn) continue;
            this._waiting.delete(command);
            this._observers?.lost(what);
        }
    }

    /** The service went away, or another took its place. */
    disconnected() {
        this._reconnected = true;
    }
}

/** What the server's refusal of a change to Now means, in a sentence. */
export function refusal(reason) {
    switch (reason?.code) {
    case 'conflict': return 'The queue changed on another device.';
    case 'expired': return 'The request expired before it could be confirmed.';
    case 'missing_task': return 'The task no longer exists.';
    default: return 'The sync server refused it. It is kept for review in the app.';
    }
}
