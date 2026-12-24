// Connection lifetime and recovery, independent of GNOME actors. The runtime
// supplies D-Bus and one-shot timers; tests drive the same interface explicitly.
const RETRY_MS = 1500;
const RETRY_MAX_MS = 60000;

export class QueueConnection {
    /**
     * `observers` are told, by name:
     * - `state(state)`: the queue as the service has it, its sync status in
     *   `sync` when the queue is shared; `null` while there is no service.
     *   Told whole whenever either changes, so there is one state to show.
     * - `settings(settings)`: the app's settings.
     * - `settled(settlement)`: the server's receipt for a change to Now.
     * - `flash(event)`: a flash to draw.
     * - `warning(message)`: a problem the service has to tell, once each.
     */
    constructor(runtime, observers) {
        this._runtime = runtime;
        this._observers = observers;
        this._destroyed = false;
        this._owner = null;
        this._stopping = false;
        this._retry = null;
        this._retryMs = RETRY_MS;
        this._reads = 0;
        this._stateReady = false;
        this._settingsReady = false;
        this._stateVersion = 0;
        this._syncVersion = 0;
        // The state last told, and the sync status last heard: a status can
        // come before the queue it belongs to.
        this._state = null;
        this._sync = null;
        this._settingsVersion = 0;
        this._pending = new Set();
        this._forgetProblems();
        runtime.start({
            ready: error => {
                if (this._destroyed) return;
                if (error) {
                    this._tellState(null);
                    this._scheduleRetry();
                    return;
                }
                if (runtime.owner !== this._owner) this._ownerChanged(runtime.owner);
                else this._refresh();
            },
            ownerChanged: owner => this._ownerChanged(owner),
            signal: (sender, name, value) => this._signal(sender, name, value),
        });
    }

    // Explicit user requests may wake an app that deliberately stopped.
    refresh() {
        if (this._destroyed) return;
        this._stopping = false;
        this._cancelRetry();
        this._refresh();
    }

    /**
     * Send a request; `done` is told how it went. An answer that comes after
     * this connection is gone goes to `late` instead, if given: a change it
     * sent may still be the business of whoever outlives the connection.
     */
    request(method, args = [], done = () => {}, late = null) {
        if (this._destroyed) return;
        this._stopping = false;
        this._cancelRetry();
        const request = {done};
        this._pending.add(request);
        const runtime = this._runtime;
        this._runtime.call(method, args, (result, error) => {
            // Never replay an action: it may have committed before its reply
            // was lost. Reads reconcile what the app actually persisted.
            // Read the D-Bus error name before stripping it for display.
            const pendingCommand = error ? runtime.pendingCommand?.(error) : null;
            const failure = error ? new Error(runtime.errorMessage(error)) : null;
            if (failure && pendingCommand) failure.pendingCommand = pendingCommand;
            if (this._destroyed) {
                late?.(result, failure);
                return;
            }
            if (!this._pending.delete(request)) return;
            done(result, failure);
            if (this._destroyed || this._stopping) return;
            if (error && this._runtime.isUnavailable(error)) {
                this._idle();
            } else {
                this._refresh();
            }
        });
    }

    _ownerChanged(owner) {
        if (this._destroyed || owner === this._owner) return;
        const previous = this._owner;
        this._owner = owner;
        this._forgetProblems();
        this._sync = null;
        ++this._syncVersion;
        this._stateReady = this._settingsReady = false;
        ++this._reads;
        // null -> owner is ordinary D-Bus activation. Requests already sent
        // while idle belong to that activation and must be allowed to finish.
        if (previous) {
            const pending = [...this._pending];
            this._pending.clear();
            for (const {done} of pending) {
                if (this._destroyed) return;
                done(null, new Error('The connection changed before the result could be confirmed. Check the queue before trying again.'));
            }
            if (this._destroyed) return;
            this._tellState(null);
        }
        if (owner) {
            this._stopping = false;
            this._cancelRetry();
            this._refresh();
        } else if (!this._stopping) {
            this._scheduleRetry();
        }
    }

    _signal(sender, name, value) {
        if (this._destroyed || !this._owner || sender !== this._owner) return;
        switch (name) {
        case 'Stopping':
            this._stopping = true;
            ++this._reads;
            this._cancelRetry();
            break;
        case 'Changed':
            ++this._stateVersion;
            this._readState(value);
            break;
        case 'SyncStatusChanged':
            ++this._syncVersion;
            this._sync = this._parse(value);
            if (this._state) this._tellState({...this._state, sync: this._sync});
            break;
        case 'CommandSettled': {
            const settlement = this._parse(value);
            if (settlement?.command) this._observers.settled(settlement);
            break;
        }
        case 'SettingsChanged':
            ++this._settingsVersion;
            this._readSettings(value);
            break;
        case 'Flash': {
            const event = this._parse(value);
            if (event?.title) this._observers.flash(event);
            break;
        }
        case 'Problem': {
            // What the service has to say, under the id it keeps it by.
            const problem = this._parse(value);
            if (!problem) break;
            this._legacy = false;
            this._early = [];
            this._tellProblem(problem);
            break;
        }
        case 'DurabilityWarning':
            // Sent beside each Problem, for extensions that predate it. A
            // service that sends Problem has its problems told from that; one
            // that predates it has only this. Until it is known which, the
            // message is held.
            if (this._legacy) this._observers.warning(value);
            else if (this._legacy === null) this._early = [...this._early, value].slice(-16);
            break;
        }
    }

    _refresh() {
        if (this._destroyed || this._stopping) return;
        this._cancelRetry();
        // Recovery means both snapshots, and the problems told lately, were
        // read in this refresh. A working task stream must not reset retries
        // for broken settings.
        this._stateReady = this._settingsReady = this._problemsReady = false;
        const reads = ++this._reads;
        const stateVersion = this._stateVersion;
        const syncVersion = this._syncVersion;
        const settingsVersion = this._settingsVersion;
        const current = () => !this._destroyed && !this._stopping && reads === this._reads;
        this._runtime.call('GetSettings', [], (result, error) => {
            if (!current() || settingsVersion !== this._settingsVersion) return;
            if (error) this._scheduleRetry();
            else this._readSettings(result[0]);
        });
        this._runtime.call('GetState', [], (result, error) => {
            if (!current() || stateVersion !== this._stateVersion) return;
            if (!error) {
                this._readState(result[0], syncVersion);
                return;
            }
            this._tellState(null);
            if (this._runtime.isUnavailable(error)) this._idle();
            else this._scheduleRetry();
        });
        this._readProblems();
    }

    /**
     * A new owner's problems are its own: it has told none of them here yet,
     * and whether it can be asked for them is not known until it answers.
     */
    _forgetProblems() {
        this._legacy = null;
        this._early = [];
        this._told = new Set();
        this._problemReads = (this._problemReads ?? 0) + 1;
    }

    /**
     * Ask the service for the problems it told lately, which a signal can
     * have missed: one told before this side took the service on as its
     * owner. A failed read is tried again. A service that cannot be asked
     * predates the Problem signal too, and its warnings are all there is:
     * those held meanwhile are told.
     */
    _readProblems() {
        if (this._destroyed || this._stopping) return;
        if (this._legacy) {
            this._problemsReady = true;
            return;
        }
        const reads = ++this._problemReads;
        this._runtime.call('GetProblems', [], (result, error) => {
            if (this._destroyed || reads !== this._problemReads) return;
            if (error) {
                if (!this._runtime.isUnknownMethod(error)) {
                    this._scheduleRetry();
                    return;
                }
                this._legacy = true;
                const early = this._early;
                this._early = [];
                for (const message of early) this._observers.warning(message);
            } else {
                this._legacy = false;
                this._early = [];
                const problems = this._parse(result[0])?.problems;
                if (Array.isArray(problems)) for (const problem of problems) this._tellProblem(problem);
            }
            this._problemsReady = true;
            this._recovered();
        });
    }

    /**
     * Tell a problem, unless this owner's has been told already. A signal
     * can tell a newer problem before a read tells an older one it missed,
     * so each id told is remembered, not just the last. The service keeps
     * only its sixteen newest, so the newest few dozen told are enough.
     */
    _tellProblem(problem) {
        if (typeof problem?.id !== 'number' || typeof problem.message !== 'string') return;
        if (this._told.has(problem.id)) return;
        this._told.add(problem.id);
        if (this._told.size > 32) this._told.delete(Math.min(...this._told));
        this._observers.warning(problem.message);
    }

    _parse(json) {
        try {
            const value = JSON.parse(json);
            return value && typeof value === 'object' && !Array.isArray(value) ? value : null;
        } catch (_error) {
            return null;
        }
    }

    /** A state read when the sync status was at `syncVersion`; a newer status stands. */
    _readState(json, syncVersion = this._syncVersion) {
        const state = this._parse(json);
        if (state) {
            if (syncVersion !== this._syncVersion) state.sync = this._sync;
            else this._sync = state.sync ?? null;
        }
        this._stateReady = state !== null;
        if (state) this._recovered();
        else this._scheduleRetry();
        this._tellState(state);
    }

    _tellState(state) {
        this._state = state;
        this._observers.state(state);
    }

    _readSettings(json) {
        const settings = this._parse(json);
        this._settingsReady = settings !== null;
        if (!settings) {
            this._scheduleRetry();
            return;
        }
        this._recovered();
        this._observers.settings(settings);
    }

    _recovered() {
        if (!this._stateReady || !this._settingsReady || !this._problemsReady) return;
        this._retryMs = RETRY_MS;
        this._cancelRetry();
    }

    _idle() {
        this._stateReady = this._settingsReady = this._problemsReady = false;
        ++this._reads;
        // No service, no problems: an answer still to come is let go.
        ++this._problemReads;
        this._cancelRetry();
        this._tellState(null);
    }

    _scheduleRetry() {
        if (this._destroyed || this._stopping || this._retry !== null) return;
        this._retry = this._runtime.schedule(this._retryMs, () => {
            this._retry = null;
            this._refresh();
        });
        this._retryMs = Math.min(this._retryMs * 2, RETRY_MAX_MS);
    }

    _cancelRetry() {
        if (this._retry === null) return;
        this._runtime.cancel(this._retry);
        this._retry = null;
    }

    destroy() {
        if (this._destroyed) return;
        this._destroyed = true;
        this._cancelRetry();
        this._pending.clear();
        this._runtime.destroy();
        this._observers = null;
    }
}
