// Changes to Now and its timer sent from here, which the sync server decides.
// Each waits for its receipt, which comes as an event and in the sync status,
// which keeps the last one and repeats it with every change after. The first
// receipt for a command settles it, whichever way it comes, so each is told
// once; another client's receipts settle nothing here.
//
// It outlives the indicator, which a locked screen destroys, so it also keeps
// what the next one has to know: what still waits, and a completion whose
// offer to undo is still to come. Independent of GNOME actors, so it is
// tested on its own.

export class FocusCommands {
    /**
     * `observers` are told, by name:
     * - `settled(what, settlement)`: a command's receipt.
     * - `lost(what)`: a command's receipt can no longer be known.
     * - `offered(undo)`: the server's offer to undo a completion sent from
     *   here, once, when it first stands.
     * - `adopted(what)`: a change sent by whoever told of them before, and
     *   still to be told of.
     *
     * `what` is what the sender gave with the command, to tell of it by; its
     * `completes` says that it completes a task. Commands outlive whoever
     * tells of them, so it holds nothing that goes with an indicator.
     */
    constructor(observers = null) {
        this._observers = observers;
        this._waiting = new Map();
        this._lastSync = null;
        // Whether the next status is the first from a service that took over,
        // or to a new teller, and so says what was decided unseen.
        this._unreconciled = false;
        // Receipts that came with nobody to tell, kept for whoever comes next.
        this._untold = [];
        // The last completion applied, until the server offers to undo it. It
        // can withhold the offer at first, as while the connection is down.
        this._completion = null;
    }

    /**
     * Tell `observers` from now on. What was sent before they came may have
     * been decided meanwhile, unheard, so the next status is taken as one
     * from a service that took over.
     */
    attach(observers) {
        this._observers = observers;
        this._unreconciled = true;
        for (const what of this._waiting.values()) observers.adopted(what);
        for (const [what] of this._untold) observers.adopted(what);
    }

    /** Keep waiting with nobody to tell: whoever told of them is going. */
    detach() {
        this._observers = null;
    }

    /**
     * Wait on `command`, sent for `what`. The receipt may have come before
     * the answer that named the command, so the last status is asked too.
     */
    sent(command, what) {
        this._waiting.set(command, what);
        this.settle(this._lastSync?.last_focus_settlement);
    }

    /** As `sent`, for an answer that came once whoever asked had gone. */
    sentLate(command, what) {
        this._observers?.adopted(what);
        this.sent(command, what);
        // The status that would have let go of it may have come already.
        if (this._observers && !this._unreconciled) this._reconcile([command]);
    }

    /** A receipt: the first for a command sent from here settles it. */
    settle(settlement) {
        const what = this._waiting.get(settlement?.command);
        if (what === undefined) return;
        this._waiting.delete(settlement.command);
        if (this._observers) this._tell(what, settlement);
        else this._untold.push([what, settlement]);
    }

    _tell(what, settlement) {
        if (what.completes && settlement.outcome?.status === 'applied') this._completion = settlement.command;
        this._observers.settled(what, settlement);
        this._offer();
    }

    _offer() {
        const undo = this._lastSync?.undo;
        if (!this._observers || !undo || undo.command !== this._completion) return;
        this._completion = null;
        this._observers.offered(undo);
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
            for (const [what, settlement] of this._untold.splice(0)) this._tell(what, settlement);
        }
        this.settle(sync?.last_focus_settlement);
        this._offer();
        if (sync && !this._unreconciled) return;
        this._unreconciled = false;
        this._reconcile();
    }

    /** Let go of these commands, or all, but for the one the service still waits on. */
    _reconcile(commands = [...this._waiting.keys()]) {
        // A device that left the shared queue waits on nothing: no receipt
        // will ever come. A service older than this extension does not say.
        const sync = this._lastSync ?? {focus_command: null};
        if (!('focus_command' in sync)) return;
        for (const command of commands) {
            const what = this._waiting.get(command);
            if (what === undefined || command === sync.focus_command) continue;
            this._waiting.delete(command);
            this._observers?.lost(what);
        }
    }

    /** The service went away, or another took its place. */
    disconnected() {
        this._unreconciled = true;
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
