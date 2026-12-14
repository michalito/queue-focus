// Queue Focus — top-bar indicator talking to the queue-focus service over D-Bus.
//
// The panel shows the current task: a tag dot, the title, and its clock as a
// pill that pauses the clock when clicked. The menu is a focus card for that
// task on the left and what runs beside it on the right: Side. Next and Later
// are left to the Queue and Board views.
//
// Titles are shown whole, on one line: the panel button and the menu grow
// sideways to fit them, and stop only where the screen does.
import Atk from 'gi://Atk';
import GObject from 'gi://GObject';
import GLib from 'gi://GLib';
import St from 'gi://St';
import Clutter from 'gi://Clutter';
import Meta from 'gi://Meta';
import Pango from 'gi://Pango';
import Shell from 'gi://Shell';

import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import {FlashOverlay} from './flash.js';
import {connectQueue} from './dbus.js';
import {FocusCommands, refusal} from './focus.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as MessageTray from 'resource:///org/gnome/shell/ui/messageTray.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';

const APP_NAME = 'Queue Focus';
const APP_ICON = 'org.queuefocus.QueueFocus-symbolic';
// How long the menu offers to undo a completion made from it.
const UNDO_MS = 8000;
const PAUSE_GLYPH = '❚❚';
// gschema key → what to do when pressed.
const KEYBINDINGS = {
    'toggle-queue': ind => ind.call('Show', 'toggle'),
    'quick-add': ind => ind.call('Show', 'add'),
    'show-board': ind => ind.call('Show', 'board'),
    'complete-current': ind => ind.completeCurrent(),
};
const {CENTER, END} = Clutter.ActorAlign;

/** "12m" or "1h02" on the clock; a paused task keeps the time it had. */
function elapsed(startedAt, pausedAt) {
    const s = Math.max(0, (pausedAt || Math.floor(Date.now() / 1000)) - startedAt);
    const h = Math.floor(s / 3600), m = Math.floor((s % 3600) / 60);
    return h > 0 ? `${h}h${String(m).padStart(2, '0')}` : `${m}m`;
}

/** The clock as the top bar shows it: the pause glyph leads. */
function panelClock(task) {
    const t = elapsed(task.started_at, task.paused_at);
    return task.paused_at ? `${PAUSE_GLYPH} ${t}` : t;
}

/** The clock as the menu's card shows it: the pause glyph trails. */
function cardClock(task) {
    const t = elapsed(task.started_at, task.paused_at);
    return task.paused_at ? `${t} ${PAUSE_GLYPH}` : t;
}

/** A task's title, quoted, for a sentence that names it. */
function quoted(title) {
    return `“${title}”`;
}

function label(text, styleClass, props = {}) {
    return new St.Label({text, style_class: styleClass, y_align: CENTER, ...props});
}

/**
 * One line of text, never wrapped. It asks for the width of its text, so
 * whatever holds it grows to fit, and the ellipsis is only for when there is
 * no more room to give.
 */
function oneLine(actor) {
    actor.clutter_text.ellipsize = Pango.EllipsizeMode.END;
    return actor;
}

function button(text, styleClass, onClick, props = {}) {
    const b = new St.Button({label: text, style_class: styleClass, can_focus: true, ...props});
    b.connect('clicked', onClick);
    return b;
}

function chip(tag) {
    return label(tag === 'work' ? 'W' : 'P', `qf-chip qf-chip-${tag}`);
}

/** Shell 48 still spells the orientation as a boolean. */
function column(styleClass, props = {}) {
    const box = new St.BoxLayout({style_class: styleClass, ...props});
    if ('orientation' in box) box.orientation = Clutter.Orientation.VERTICAL;
    else box.vertical = true;
    return box;
}

const Indicator = GObject.registerClass(
class QueueFocusIndicator extends PanelMenu.Button {
    /**
     * `focus` holds the changes to Now sent from the top bar. It outlives the
     * indicator, which a locked screen destroys, so a change refused while
     * the screen was locked is still told once it is unlocked.
     */
    _init(focus) {
        super._init(0.5, APP_NAME);
        this._state = null;
        // What the user chose on the app's Settings page. Until the service
        // answers, the top bar shows the clock, as it always has.
        this._prefs = {show_timer: true};
        this._flash = new FlashOverlay();
        this._quickAddPending = false;
        this._focus = focus;
        this._focus.attach({
            settled: (what, settlement) => this._focusSettled(what, settlement),
            lost: what => this._focusLost(what),
        });
        this._focusControls = [];
        this._syncLabel = null;
        this._entry = null;
        // Focus key → actor, for the menu currently built (see _buildMenu).
        this._focusTargets = new Map();
        this._focusKey = null;
        this._focusId = 0;
        this._tickId = 0;
        this._source = null;
        // The latest completion, while it can still be undone from here:
        // `{id, title}` for UNDO_MS, and the notification offering it when
        // the menu was closed at the time.
        this._undo = null;
        this._undoId = 0;
        this._doneNotification = null;
        // The card's clock in the menu currently built, if the card has one.
        this._cardClock = null;
        // The two columns of the menu currently built, and the widths they
        // have reached since it was opened (see _buildMenu).
        this._columns = null;
        this._columnFloors = [0, 0];

        const box = new St.BoxLayout({style_class: 'qf-box'});
        this._dot = label('●', 'qf-dot qf-dot-none');
        this._label = oneLine(label('…', 'qf-label'));
        this._clock = label('', 'qf-clock');
        // The clock is a pause button living inside the panel button. It takes
        // the press itself so the panel button never turns it into a menu
        // toggle. A plain reactive bin rather than an St.Button, whose own
        // click handling differs between Shell 48 and 50.
        this._pill = new St.Bin({
            style_class: 'qf-pill',
            child: this._clock,
            reactive: true,
            track_hover: true,
            y_align: CENTER,
            accessible_role: Atk.Role.PUSH_BUTTON,
            accessible_name: 'Pause',
        });
        this._pill.connect('button-press-event', (_actor, event) => {
            if (event.get_button() !== Clutter.BUTTON_PRIMARY) return Clutter.EVENT_PROPAGATE;
            this.togglePause();
            return Clutter.EVENT_STOP;
        });
        this._pill.connect('touch-event', (_actor, event) => {
            if (event.type() !== Clutter.EventType.TOUCH_BEGIN) return Clutter.EVENT_PROPAGATE;
            this.togglePause();
            return Clutter.EVENT_STOP;
        });
        box.add_child(this._dot);
        box.add_child(this._label);
        box.add_child(this._pill);
        this.add_child(box);

        this._connection = connectQueue({
            state: state => this._apply(state),
            status: sync => this._applySync(sync),
            settled: settlement => this._focus.settle(settlement),
            settings: settings => this._applySettings(settings),
            flash: event => this._flash.show(event),
            warning: message => Main.notifyError(APP_NAME, message),
        });

        this.menu.connect('open-state-changed', (_m, open) => {
            if (open) {
                this._capMenu();
                if (!this._quickAddPending) this._buildMenu(true);
                return;
            }
            // A closed menu's clock is nobody's business until it reopens.
            this._cardClock = null;
            this._updateClocks();
        });
        // PopupMenu refuses to open while empty, so populate it before the
        // first open-state-changed signal can ever arrive.
        this._buildMenu();
    }

    // ---- state → panel ----------------------------------------------------

    _apply(state) {
        if (!state) this._focus.disconnected();
        if (!state && this._state?.sync) this._dropUndo();
        this._state = state;
        this._applySync(state?.sync, false);
        const cur = state?.current ?? null;
        this._dot.style_class = `qf-dot qf-dot-${cur?.tag ?? 'none'}`;
        this._label.text = cur ? cur.title : (state ? 'no task' : 'queue-focus');
        // A rebuilt menu repaints the clocks itself.
        if (!this._refreshMenu()) this._updateClocks();
    }

    /**
     * Whether Now and its timer can be changed: always without sync, else as
     * the service says. A service older than this extension does not say;
     * then its own rule applies, which it enforces either way.
     */
    _focusAvailable() {
        const sync = this._state?.sync;
        if (!sync) return true;
        return sync.focus_available ?? (sync.state === 'online' && sync.pending === 0);
    }

    /** The service's line for sync; an older service only has its message. */
    _syncText() {
        const sync = this._state?.sync;
        return sync ? sync.summary ?? sync.message ?? '' : '';
    }

    _applySync(sync, refresh = true) {
        if (this._state) this._state.sync = sync;
        const enabled = this._focusAvailable();
        this._pill.reactive = enabled;
        for (const actor of this._focusControls) { actor.reactive = enabled; actor.can_focus = enabled; }
        if (this._syncLabel) { this._syncLabel.text = this._syncText(); this._syncLabel.visible = !!sync; }
        if (!sync) return;
        const previous = this._undo?.command;
        const hint = sync.undo;
        if (previous !== hint?.command || (!hint && this._undo)) {
            this._dropUndo();
            if (hint) {
                this._undo = {id: hint.task, title: hint.title, command: hint.command};
                this._undoId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, Math.max(1, hint.remaining * 1000), () => {
                    this._undoId = 0;
                    this._undo = null;
                    this._refreshMenu();
                    return GLib.SOURCE_REMOVE;
                });
                if (!this.menu.isOpen && sync.last_focus_settlement?.command === hint.command) {
                    this._doneNotification = this._notify('Done', hint.title,
                        {label: 'Undo', activate: () => this.undoComplete(hint.task)});
                }
            }
            if (refresh) this._refreshMenu();
        }
        this._focus.status(sync);
    }

    /**
     * The server decided a change to Now sent from here. A refusal is told;
     * a quick add is given its entry back, and emptied once its task is in.
     */
    _focusSettled(what, settlement) {
        what.waiting?.destroy();
        const applied = settlement.outcome?.status === 'applied';
        if (what.entry) {
            this._quickAddDone(what);
            if (applied) {
                if (what.entry.get_text() === what.text) {
                    what.entry.set_text('');
                    this.menu.close();
                }
            } else {
                this._notify('Shared task was not added', 'The queue changed or the request expired. Your draft is retained; review it before retrying.');
            }
            this._refreshMenu();
            return;
        }
        if (!applied) this._notify(`Could not ${what.doing}`, refusal(settlement.outcome?.reason));
    }

    /**
     * The service changed before the receipt for a change to Now sent from
     * here was seen, and it can no longer be known.
     */
    _focusLost(what) {
        what.waiting?.destroy();
        const doing = what.entry ? 'add the task' : what.doing;
        if (what.entry) {
            this._quickAddDone(what);
            this._refreshMenu();
        }
        this._notify(`Could not confirm: ${doing}`, 'The server\'s answer could not be confirmed. Check the queue before trying again.');
    }

    _quickAddDone(what) {
        this._quickAddPending = false;
        what.entry.clutter_text.editable = true;
    }

    _applySettings(settings) {
        this._prefs = settings;
        this._updateClocks();
    }

    /** Show the clocks, then wake up right after their next minute boundary. */
    _updateClocks() {
        this._cancelTick();
        const cur = this._state?.current;
        const timed = !!cur?.started_at;
        const paused = timed && !!cur.paused_at;
        const showing = timed && this._prefs.show_timer !== false;
        this._clock.text = showing ? panelClock(cur) : '';
        // An empty pill still carries its padding, so take it out of the box.
        this._pill.visible = showing;
        this._pill.style_class = paused ? 'qf-pill qf-pill-paused' : 'qf-pill';
        this._pill.accessible_name = paused ? 'Resume' : 'Pause';
        this._label.style_class = paused ? 'qf-label qf-label-paused' : 'qf-label';
        if (this._cardClock) this._cardClock.text = timed ? cardClock(cur) : '';
        if (!timed || paused || (!showing && !this._cardClock)) return;
        const secs = Math.max(0, Math.floor(Date.now() / 1000) - cur.started_at);
        this._tickId = GLib.timeout_add_seconds(GLib.PRIORITY_DEFAULT, 60 - (secs % 60), () => {
            this._tickId = 0;
            this._updateClocks();
            return GLib.SOURCE_REMOVE;
        });
    }

    _cancelTick() {
        if (!this._tickId) return;
        GLib.source_remove(this._tickId);
        this._tickId = 0;
    }

    // ---- widths -----------------------------------------------------------

    /**
     * Keep the menu on the screen: it is as wide as its titles, and nothing
     * upstream limits that. The panel button limits the menu's height on every
     * open, replacing its style, so the width goes in after it.
     */
    _capMenu() {
        const actor = this.menu.actor;
        const workArea = Main.layoutManager.getWorkAreaForMonitor(Main.layoutManager.primaryIndex);
        const scale = St.ThemeContext.get_for_stage(global.stage).scale_factor;
        // The shell keeps a menu its arrow's rise away from either edge.
        const edges = 2 * actor.get_theme_node().get_length('-arrow-rise') + actor.margin_left + actor.margin_right;
        const maxWidth = Math.floor((workArea.width - edges) / scale);
        actor.style = `${actor.style ?? ''} max-width: ${maxWidth}px;`;
    }

    // ---- actions ----------------------------------------------------------

    /** Fire-and-forget method call; a failure is shown to the user, not just logged. */
    call(name, ...args) {
        this._connection.request(name, args, (_res, err) => {
            if (err) this._fail(name, err);
        });
    }

    /**
     * Tell a request's failure. A change to Now sent to the server is not one:
     * it waits for the server's receipt, and `what` says what it was doing.
     * The open menu's sync line says it is waiting; with the menu shut, a
     * notification does, until the receipt.
     */
    _fail(name, err, what = {doing: 'change Now'}) {
        if (err.pendingCommand) {
            if (!this.menu.isOpen) {
                what.waiting = this._notify('Sent, waiting for confirmation');
                // Dismissed, it is gone, and nothing is left to take down.
                what.waiting.connect('destroy', () => { what.waiting = null; });
            }
            this._focus.sent(err.pendingCommand, what, this._state?.sync);
            return;
        }
        console.warn(`queue-focus: ${name} failed: ${err.message}`);
        Main.notifyError(APP_NAME, err.message);
    }

    /** Pause or resume the current task's clock. */
    togglePause() {
        if (!this._focusAvailable()) return;
        const current = this._state?.current;
        const doing = current
            ? `${current.paused_at ? 'resume' : 'pause'} ${quoted(current.title)}`
            : 'pause or resume the timer';
        this._connection.request('TogglePause', [], (res, err) => {
            if (err) {
                this._fail('TogglePause', err, {doing});
                return;
            }
            if (res[0]) {
                this._dropUndo();
                this._refreshMenu();
            }
        }, this._late(doing));
    }

    /** Make a listed task the current one. */
    promote(task) {
        if (!this._focusAvailable()) return;
        const doing = `make ${quoted(task.title)} current`;
        this._connection.request('Promote', [task.id], (_res, err) => {
            if (err) {
                this._fail('Promote', err, {doing});
                return;
            }
            this._dropUndo();
            this._refreshMenu();
        }, this._late(doing));
    }

    /** Complete the current task, then offer to undo that. */
    completeCurrent() {
        if (!this._focusAvailable()) return;
        // The task, as it was when sent: by a refusal it may have gone.
        const current = this._state?.current?.title;
        const doing = current ? `complete ${quoted(current)}` : 'complete the current task';
        this._connection.request('CompleteCurrent', [], (res, err) => {
            if (err) {
                this._fail('CompleteCurrent', err, {doing});
                return;
            }
            const [id, title] = res;
            if (!id) {
                this._notify('Nothing in Now');
                return;
            }
            this._offerUndo(id, title);
        }, this._late(doing));
    }

    /** Mark a listed task done, then offer to undo that. */
    completeTask(task) {
        const doing = `complete ${quoted(task.title)}`;
        this._connection.request('Complete', [task.id], (_res, err) => {
            if (err) {
                this._fail('Complete', err, {doing});
                return;
            }
            this._offerUndo(task.id, task.title);
        }, this._late(doing));
    }

    /**
     * Offer to undo the completion just made. The menu shows the offer while
     * it is open; a completion made from a shortcut is offered where the user
     * is looking instead, in a notification. Only the latest completion can
     * be undone, so an earlier offer is retired first.
     */
    _offerUndo(id, title) {
        if (this._state?.sync) return; // Only the server can offer shared undo.
        this._dropUndo();
        this._undo = {id, title};
        this._undoId = GLib.timeout_add(GLib.PRIORITY_DEFAULT, UNDO_MS, () => {
            this._undoId = 0;
            this._undo = null;
            this._refreshMenu();
            return GLib.SOURCE_REMOVE;
        });
        // A pending quick-add holds the menu steady; use a notification when
        // it prevents the inline offer from being rendered.
        if (this.menu.isOpen && this._refreshMenu()) return;
        this._doneNotification = this._notify('Done', title,
            {label: 'Undo', activate: () => this.undoComplete(id)});
        this._doneNotification.connect('destroy', notification => {
            if (this._doneNotification === notification) this._doneNotification = null;
        });
    }

    /**
     * Withdraw the offer: it was taken, it timed out, or the queue changed
     * again from here, which the service would refuse to undo across anyway.
     */
    _dropUndo() {
        if (this._undoId) {
            GLib.source_remove(this._undoId);
            this._undoId = 0;
        }
        this._undo = null;
        this._doneNotification?.destroy();
    }

    undoComplete(id) {
        const title = this._undo?.id === id ? this._undo.title : null;
        const doing = title ? `undo completing ${quoted(title)}` : 'undo the completion';
        this._connection.request('UndoComplete', [id], (res, err) => {
            if (err) {
                this._fail('UndoComplete', err, {doing});
                return;
            }
            if (!res[0]) this._notify('Nothing to undo', 'The queue changed since.');
            this._dropUndo();
            this._refreshMenu();
        }, this._late(doing));
    }

    /**
     * What to do with an answer that comes after this indicator has gone, as
     * when the screen locked before the service replied: a change to Now it
     * names still waits on the server, with the extension, which tells of it
     * once there is an indicator again.
     */
    _late(doing) {
        const focus = this._focus;
        return (_result, err) => {
            if (err?.pendingCommand) focus.sent(err.pendingCommand, {doing});
        };
    }

    /** Show a transient banner from the extension's own source and return it. */
    _notify(title, body = null, action = null) {
        if (!this._source) {
            this._source = new MessageTray.Source({title: APP_NAME, iconName: APP_ICON});
            this._source.connect('destroy', () => {
                this._source = null;
            });
            Main.messageTray.add(this._source);
        }
        const notification = new MessageTray.Notification({
            source: this._source, title, body, isTransient: true,
        });
        if (action) notification.addAction(action.label, action.activate);
        this._source.addNotification(notification);
        return notification;
    }

    // ---- menu -------------------------------------------------------------

    /** Remember `actor` under `key` so a rebuild can hand focus back to it. */
    _focusable(key, actor) {
        this._focusTargets.set(key, actor);
        if (key === 'done' || key === 'pause' || key.endsWith(':promote')) {
            this._focusControls.push(actor);
            actor.reactive = this._focusAvailable();
            actor.can_focus = this._focusAvailable();
        }
        return actor;
    }

    /** The focus target holding key focus, or the one a pending restore is about to. */
    _focusedKey() {
        if (this._focusId) return this._focusKey;
        const focus = global.stage.get_key_focus();
        if (!focus) return null;
        for (const [key, actor] of this._focusTargets) {
            if (actor.contains(focus)) return key;
        }
        return null;
    }

    /**
     * Give key focus to a target once the menu has settled (the shell moves
     * focus itself while opening). A target that no longer exists, because
     * its task went away, falls back to the entry.
     */
    _restoreFocus(key) {
        this._cancelFocus();
        if (!key) return;
        this._focusKey = key;
        this._focusId = GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
            this._focusId = 0;
            (this._focusTargets.get(key) ?? this._entry)?.grab_key_focus();
            return GLib.SOURCE_REMOVE;
        });
    }

    _cancelFocus() {
        if (!this._focusId) return;
        GLib.source_remove(this._focusId);
        this._focusId = 0;
    }

    /** Rebuild the open menu after the queue, or the undo on offer, changed. */
    _refreshMenu() {
        if (!this.menu.isOpen || this._quickAddPending) return false;
        this._buildMenu();
        return true;
    }

    _buildMenu(fresh = false) {
        // A rebuild while the menu is open (a Changed signal from another client)
        // must not eat what the user is doing: carry the quick-add draft over
        // and put key focus back where it was. A fresh open focuses the entry.
        const focusKey = fresh ? 'entry' : this._focusedKey();
        const draft = this._entry?.get_text() ?? '';
        // Keep each column's width while open. Keeping only the total lets a
        // shorter current title redistribute space and move Done/Pause under
        // the pointer. Closing lets both columns shrink again.
        this._columnFloors = this._columnFloors.map((floor, i) => {
            if (fresh) return 0;
            const col = this._columns?.get_child_at_index(i);
            // Changed and a method reply can rebuild before the next frame.
            // An unallocated actor reports its uncapped natural width.
            return col?.has_allocation() ? Math.max(floor, col.width) : floor;
        });
        this._focusTargets = new Map();
        this._focusControls = [];
        this._entry = null;
        this._cardClock = null;
        this.menu.removeAll();

        // One inert item holds the whole layout; the menu's own keyboard
        // navigation still works between the focusable actors inside it.
        const item = new PopupMenu.PopupBaseMenuItem({reactive: false, can_focus: false, style_class: 'qf-menu'});
        const columns = new St.BoxLayout({style_class: 'qf-columns', x_expand: true});
        // As a style, not as the actor's min_width: a forced request is used
        // as it stands, and one below what the content asks for is an error
        // the shell does not survive. A style is settled with the content.
        const scale = St.ThemeContext.get_for_stage(global.stage).scale_factor;
        for (const [i, col] of [this._focusColumn(), this._queueColumn(draft)].entries()) {
            if (this._columnFloors[i]) col.style = `min-width: ${this._columnFloors[i] / scale}px;`;
            columns.add_child(col);
        }
        item.add_child(columns);
        this._columns = columns;
        this.menu.addMenuItem(item);
        this._updateClocks();
        this._restoreFocus(focusKey);
    }

    /** Left: the current task as a card, its actions, and the view buttons. */
    _focusColumn() {
        const st = this._state;
        const cur = st?.current ?? null;
        const accent = `qf-accent-${cur?.tag ?? 'none'}`;
        const paused = !!cur?.paused_at;
        const col = column('qf-left');
        col.add_child(this._card(cur, accent, paused));

        if (cur) {
            const actions = new St.BoxLayout({style_class: 'qf-actions'});
            actions.add_child(this._focusable('done',
                button('✓ Done', `qf-btn qf-primary ${accent}`, () => this.completeCurrent(), {x_expand: true})));
            actions.add_child(this._focusable('pause',
                button(paused ? '▶ Resume' : `${PAUSE_GLYPH} Pause`, 'qf-btn qf-secondary',
                    () => this.togglePause(), {x_expand: true})));
            col.add_child(actions);
        } else if (!st) {
            col.add_child(this._focusable('start',
                button('Start the service', 'qf-btn qf-secondary', () => this._connection.refresh())));
        }

        if (this._undo) {
            const {id, title} = this._undo;
            const row = new St.BoxLayout({style_class: 'qf-undo'});
            // The one line that is not a task but a report on one, arriving
            // under a pointer that has just pressed Done. It takes the width
            // the column has and asks for none, so it cannot move the menu.
            // Both requests are forced together: on its own either could
            // cross the text's, which the shell does not survive.
            row.add_child(oneLine(label(`Done · ${title}`, 'qf-undo-text',
                {x_expand: true, min_width: 0, natural_width: 0})));
            row.add_child(this._focusable('undo', button('↶ Undo', 'qf-undo-btn', () => this.undoComplete(id))));
            col.add_child(row);
        }

        this._syncLabel = label(this._syncText(), 'qf-sync-status', {x_expand: true});
        this._syncLabel.clutter_text.line_wrap = true;
        this._syncLabel.clutter_text.line_wrap_mode = Pango.WrapMode.WORD_CHAR;
        this._syncLabel.visible = !!st?.sync;
        col.add_child(this._syncLabel);
        col.add_child(this._footer());
        return col;
    }

    /** The current task, washed with its tag's accent: NOW, title, clock. */
    _card(cur, accent, paused) {
        const card = column(`qf-card ${accent}`);
        const head = new St.BoxLayout({style_class: 'qf-card-head'});
        head.add_child(label('NOW', 'qf-section'));
        if (cur?.tag) head.add_child(chip(cur.tag));
        if (paused) head.add_child(label('PAUSED', 'qf-paused', {x_expand: true, x_align: END}));
        card.add_child(head);
        if (!cur) {
            const hint = this._state ? 'Nothing in Now.\nPick one from Side →\nor add one with !' : 'The service is not running.';
            card.add_child(label(hint, 'qf-card-empty', {y_expand: true}));
            return card;
        }
        card.add_child(oneLine(new St.Label({text: cur.title, style_class: 'qf-card-title'})));
        if (cur.started_at) {
            this._cardClock = label('', `qf-card-clock${paused ? ' qf-card-clock-paused' : ''}`,
                {y_expand: true, y_align: END});
            card.add_child(this._cardClock);
        }
        return card;
    }

    /** The view buttons along the bottom of the left column. */
    _footer() {
        const row = new St.BoxLayout({style_class: 'qf-footer', y_expand: true, y_align: END});
        const open = (text, view, styleClass = 'qf-open-btn', props = {}) => this._focusable(`open:${view}`,
            button(text, styleClass, () => {
                this.call('Show', view);
                this.menu.close();
            }, props));
        row.add_child(open('Queue', 'queue'));
        row.add_child(open('Board', 'board'));
        row.add_child(open('⚙', 'settings', 'qf-open-btn qf-gear',
            {x_expand: true, x_align: END, accessible_name: 'Settings'}));
        return row;
    }

    /** Right: the quick-add entry, then Side. */
    _queueColumn(draft) {
        const st = this._state;
        const cur = st?.current ?? null;
        const col = column('qf-right', {x_expand: true});
        col.add_child(this._quickAdd(draft));

        const scroll = new St.ScrollView({
            style_class: 'qf-scroll',
            hscrollbar_policy: St.PolicyType.NEVER,
            vscrollbar_policy: St.PolicyType.AUTOMATIC,
            overlay_scrollbars: true,
            x_expand: true,
        });
        // Side cards take a wash of the current task's accent, like the card.
        const list = column(`qf-list qf-accent-${cur?.tag ?? 'none'}`, {x_expand: true});
        scroll.child = list;
        col.add_child(scroll);
        if (!st) return col;

        list.add_child(label('SIDE', 'qf-section qf-list-head'));
        const side = column('qf-side');
        for (const t of st.side) side.add_child(this._sideCard(t));
        if (!st.side.length) {
            const empty = label('Nothing on the side.\nAdd one with @side.', 'qf-side-empty-text',
                {x_align: CENTER});
            empty.clutter_text.line_alignment = Pango.Alignment.CENTER;
            side.add_child(new St.Bin({style_class: 'qf-side-empty', child: empty, x_expand: true}));
        }
        list.add_child(side);
        return col;
    }

    _quickAdd(draft) {
        const entry = new St.Entry({
            hint_text: 'Add…  !now  #w #p  @later @side',
            text: draft,
            x_expand: true,
            style_class: 'qf-entry',
            can_focus: true,
        });
        entry.clutter_text.connect('activate', () => {
            if (this._quickAddPending) return;
            const draftText = entry.get_text();
            const text = draftText.trim();
            if (!text) return;
            this._quickAddPending = true;
            // An empty bucket means "Now if it is empty, else wherever Settings says".
            this._connection.request('Add', [text, ''], (_res, err) => {
                if (err?.pendingCommand) {
                    // The menu stays open while it waits, and its sync line says so.
                    entry.clutter_text.editable = false;
                    this._focus.sent(err.pendingCommand, {entry, text: draftText}, this._state?.sync);
                    return;
                }
                this._quickAddPending = false;
                if (err) {
                    this._fail('Add', err);
                    return;
                }
                this._dropUndo();
                entry.set_text('');
                this.menu.close();
            }, this._late(`add ${quoted(text)}`));
        });
        this._entry = this._focusable('entry', entry);
        return entry;
    }

    /**
     * A Side task with its actions, shown while the pointer or key focus is on
     * it. Hidden, they still take their room, so revealing them moves nothing.
     */
    _sideCard(task) {
        const row = new St.BoxLayout({style_class: 'qf-side-card', reactive: true, track_hover: true});
        if (task.tag) row.add_child(chip(task.tag));
        row.add_child(oneLine(label(task.title, 'qf-side-title', {x_expand: true})));
        const actions = new St.BoxLayout({style_class: 'qf-side-actions', y_align: CENTER, opacity: 0});
        const promote = button('↑', 'qf-act', () => this.promote(task), {accessible_name: 'Make current'});
        const done = button('✓', 'qf-act', () => this.completeTask(task), {accessible_name: 'Done'});
        actions.add_child(this._focusable(`task:${task.id}:promote`, promote));
        actions.add_child(this._focusable(`task:${task.id}:done`, done));
        row.add_child(actions);
        const reveal = () => {
            actions.opacity = row.hover || promote.has_key_focus() || done.has_key_focus() ? 255 : 0;
        };
        row.connect('notify::hover', reveal);
        for (const b of [promote, done]) {
            b.connect('key-focus-in', reveal);
            b.connect('key-focus-out', reveal);
        }
        return row;
    }

    destroy() {
        // What waits on the server stays with the extension, without the
        // actors and notifications that go with this indicator.
        this._focus.detach(what => ({doing: what.doing ?? `add ${quoted(what.text.trim())}`}));
        this._flash.destroy();
        this._cancelTick();
        this._dropUndo();
        this._connection.destroy();
        this._cancelFocus();
        this._source?.destroy();
        this._entry = null;
        this._cardClock = null;
        this._columns = null;
        this._focusTargets.clear();
        super.destroy();
    }
});

export default class QueueFocusExtension extends Extension {
    enable() {
        // Kept from one enabling to the next: locking the screen disables
        // the extension, and the changes sent before it still wait.
        this._focus ??= new FocusCommands();
        this._indicator = new Indicator(this._focus);
        // Beside Activities, where a title can grow. The panel gives its left
        // box only the room up to the clock, so a long title is cut there by
        // the panel itself; in the centre it would push the clock about with
        // every task and have to be measured against both sides.
        Main.panel.addToStatusArea(this.uuid, this._indicator, 1, 'left');

        // Global shortcuts, configurable via the extension's gsettings schema.
        this._settings = this.getSettings();
        for (const [name, action] of Object.entries(KEYBINDINGS)) {
            Main.wm.addKeybinding(name, this._settings,
                Meta.KeyBindingFlags.IGNORE_AUTOREPEAT,
                Shell.ActionMode.NORMAL | Shell.ActionMode.OVERVIEW,
                () => {
                    if (this._indicator) action(this._indicator);
                });
        }
    }

    disable() {
        for (const name of Object.keys(KEYBINDINGS)) Main.wm.removeKeybinding(name);
        this._settings = null;
        this._indicator?.destroy();
        this._indicator = null;
    }
}
