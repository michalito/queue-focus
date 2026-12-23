// The top bar's button: a tag dot, the current task's title, and its clock as
// a pill that pauses the clock when clicked. It opens the menu (menu.js), asks
// the service for what the user wants, and tells how that went.
//
// Titles are shown whole, on one line: the panel button and the menu grow
// sideways to fit them, and stop only where the screen does.
import Atk from 'gi://Atk';
import Clutter from 'gi://Clutter';
import GObject from 'gi://GObject';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PanelMenu from 'resource:///org/gnome/shell/ui/panelMenu.js';
import {connectQueue} from './dbus.js';
import {FlashOverlay} from './flash.js';
import {refusal} from './focus.js';
import {QueueMenu, oneLine} from './menu.js';
import {Notices} from './notices.js';
import * as timers from './timers.js';
import {UndoOffer} from './undo.js';
import {view} from './view.js';

const APP_NAME = 'Queue Focus';
const APP_ICON = 'org.queuefocus.QueueFocus-symbolic';
const {CENTER} = Clutter.ActorAlign;

/** A task's title, quoted, for a sentence that names it. */
function quoted(title) {
    return `“${title}”`;
}

export const Indicator = GObject.registerClass(
class QueueFocusIndicator extends PanelMenu.Button {
    /**
     * `focus` holds the changes to Now sent from the top bar. It outlives the
     * indicator, which a locked screen destroys, so a change refused while
     * the screen was locked is still told once it is unlocked.
     */
    _init(focus) {
        super._init(0.5, APP_NAME);
        // What the service said last; undefined until it is known.
        this._state = undefined;
        this._showTimer = true;
        // The add sent from the menu's entry whose task is not in yet: maybe
        // from the last indicator's, before the screen was locked.
        this._adding = focus.untold.find(what => what.draft !== undefined) ?? null;
        // Notices that something else can end: a completion's, with the id of
        // its task, and the one that says a change waits for the server. The
        // server takes one change to Now at a time, so there is one of each.
        this._doneNotice = null;
        this._sentNotice = null;
        // The command of a shared completion made here and applied, until the
        // server's offer to undo it is told.
        this._applied = null;
        this._tick = null;
        this._undo = new UndoOffer(timers, () => this._render());
        this._notices = new Notices(APP_NAME, APP_ICON);
        this._flash = new FlashOverlay();
        this._focus = focus;
        this._focus.attach({
            settled: (what, settlement) => this._settled(what, settlement),
            lost: what => this._lost(what),
        });

        this._buildPanel();
        this._menu = new QueueMenu(this.menu, {
            complete: task => this._complete(task),
            promote: task => this._promote(task),
            togglePause: () => this._togglePause(),
            undo: id => this._undoComplete(id),
            add: draft => this._add(draft),
            show: name => {
                this.showView(name);
                this.menu.close();
            },
            start: () => this._connection.refresh(),
        }, this._adding?.draft);
        this.menu.connect('open-state-changed', (_menu, open) => {
            if (!open) return;
            // It is only drawn while it is open.
            this._render();
            this._menu.opened();
        });
        this._render();

        this._connection = connectQueue({
            state: state => this._stateChanged(state),
            settled: settlement => this._focus.settle(settlement),
            settings: settings => {
                this._showTimer = settings.show_timer !== false;
                this._render();
            },
            flash: event => this._flash.show(event),
            warning: message => Main.notifyError(APP_NAME, message),
        });
    }

    destroy() {
        // What waits on the server stays with the extension.
        this._focus.detach();
        this._connection.destroy();
        this._undo.end();
        this._cancelTick();
        this._menu.destroy();
        this._flash.destroy();
        this._notices.destroy();
        super.destroy();
    }

    // ---- what is shown ------------------------------------------------------

    _buildPanel() {
        this._dot = new St.Label({text: '●', y_align: CENTER});
        this._label = oneLine(new St.Label({y_align: CENTER}));
        this._clock = new St.Label({style_class: 'qf-clock', y_align: CENTER});
        // The clock is a pause button living inside the panel button. It takes
        // the press itself so the panel button never turns it into a menu
        // toggle. A plain reactive bin rather than an St.Button, whose own
        // click handling differs between Shell 48 and 50.
        this._pill = new St.Bin({
            child: this._clock,
            reactive: true,
            track_hover: true,
            y_align: CENTER,
            accessible_role: Atk.Role.PUSH_BUTTON,
        });
        this._pill.connect('button-press-event', (_actor, event) => {
            if (event.get_button() !== Clutter.BUTTON_PRIMARY) return Clutter.EVENT_PROPAGATE;
            this._togglePause();
            return Clutter.EVENT_STOP;
        });
        this._pill.connect('touch-event', (_actor, event) => {
            if (event.type() !== Clutter.EventType.TOUCH_BEGIN) return Clutter.EVENT_PROPAGATE;
            this._togglePause();
            return Clutter.EVENT_STOP;
        });
        const box = new St.BoxLayout({style_class: 'qf-box'});
        for (const part of [this._dot, this._label, this._pill]) box.add_child(part);
        this.add_child(box);
    }

    _stateChanged(state) {
        this._state = state;
        if (state) {
            this._focus.status(state.sync ?? null);
        } else {
            this._focus.disconnected();
            // The service only remembers a completion while it runs.
            this._undo.end();
        }
        this._render();
    }

    /** Draw everything as it stands now. Whatever changes it, this is all that follows. */
    _render() {
        const shown = view({
            state: this._state,
            showTimer: this._showTimer,
            completed: this._undo.task,
            now: Math.floor(Date.now() / 1000),
        });
        this._shown = shown;
        const {paused, panelClock} = shown;
        this._dot.style_class = `qf-dot qf-dot-${shown.accent}`;
        this._label.text = shown.title;
        this._label.style_class = paused ? 'qf-label qf-label-paused' : 'qf-label';
        // An empty pill still carries its padding, so take it out of the box.
        this._pill.visible = panelClock !== null;
        this._pill.reactive = shown.focusAvailable;
        this._pill.style_class = paused ? 'qf-pill qf-pill-paused' : 'qf-pill';
        this._pill.accessible_name = paused ? 'Resume' : 'Pause';
        this._clock.text = panelClock ?? '';
        if (this.menu.isOpen) this._menu.update(shown, this._adding !== null);
        this._tellOffer(shown.undo);

        this._cancelTick();
        if (shown.nextMinute !== null && (panelClock !== null || this.menu.isOpen)) {
            this._tick = timers.schedule(shown.nextMinute * 1000, () => {
                this._tick = null;
                this._render();
            });
        }
    }

    _cancelTick() {
        if (this._tick !== null) timers.cancel(this._tick);
        this._tick = null;
    }

    // ---- what the user asks for -----------------------------------------------

    /** Show one of the app's windows; `toggle` hides the queue if it is up. */
    showView(name) {
        this._connection.request('Show', [name], (_result, error) => {
            if (error) this._failed('Show', error);
        });
    }

    /**
     * Complete the current task, then offer to undo that. For the shortcut,
     * which can be pressed before the service has said what is current.
     */
    completeCurrent() {
        const title = this._state?.current?.title;
        this._change('CompleteCurrent', [], {
            doing: title ? `complete ${quoted(title)}` : 'complete the current task',
            completes: true,
        }, ([id, completed]) => {
            if (id) this._completed({id, title: completed});
            else this._notices.show('Nothing in Now');
        });
    }

    /** Mark the task a button is for done, then offer to undo that. */
    _complete(task) {
        this._change('Complete', [task.id], {doing: `complete ${quoted(task.title)}`, completes: true},
            () => this._completed(task));
    }

    _togglePause() {
        const current = this._state?.current;
        const doing = current
            ? `${current.paused_at ? 'resume' : 'pause'} ${quoted(current.title)}`
            : 'pause or resume the timer';
        this._change('TogglePause', [], {doing}, ([toggled]) => {
            if (toggled) this._undo.end();
        });
    }

    /** Make a listed task the current one. */
    _promote(task) {
        this._change('Promote', [task.id], {doing: `make ${quoted(task.title)} current`},
            () => this._undo.end());
    }

    _undoComplete(id) {
        const {undo} = this._shown;
        const doing = undo?.id === id ? `undo completing ${quoted(undo.title)}` : 'undo the completion';
        this._change('UndoComplete', [id], {doing}, ([undone]) => {
            if (!undone) this._notices.show('Nothing to undo', 'The queue changed since.');
            this._undo.end();
        });
    }

    /** Add the task a draft names; the entry keeps the draft until it is in. */
    _add(draft) {
        const text = draft.trim();
        if (!text || this._adding) return;
        this._adding = {doing: `add ${quoted(text)}`, draft};
        // An empty bucket means "Now if it is empty, else wherever Settings says".
        this._change('Add', [text, ''], this._adding, () => {
            this._undo.end();
            this._added();
        });
        this._render();
    }

    /**
     * Ask the service for a change to the queue. `what.doing` names it, for a
     * sentence that says how it went wrong. `applied` is told the answer once
     * it is done; a change to a shared Now is instead sent to the server, and
     * `_settled` told of its receipt. A locked screen destroys the indicator:
     * an answer that comes after that names what still waits on the server,
     * which stays with the extension until there is an indicator again.
     */
    _change(method, args, what, applied) {
        this._connection.request(method, args, (result, error) => {
            if (error?.pendingCommand) {
                this._sent(error.pendingCommand, what);
            } else if (error) {
                if (this._adding === what) this._adding = null;
                this._failed(method, error);
            } else {
                applied(result);
            }
            this._render();
        }, (_result, error) => {
            if (error?.pendingCommand) this._focus.sent(error.pendingCommand, what);
        });
    }

    // ---- how it went ------------------------------------------------------------

    /** A request's failure is shown to the user, not just logged. */
    _failed(method, error) {
        console.warn(`queue-focus: ${method} failed: ${error.message}`);
        Main.notifyError(APP_NAME, error.message);
    }

    /**
     * A change waits for the server's receipt. The open menu's sync line says
     * so; with the menu shut, a notification does, until the receipt.
     */
    _sent(command, what) {
        if (!this.menu.isOpen) this._sentNotice = this._notices.show('Sent, waiting for confirmation');
        this._focus.sent(command, what);
    }

    /** The server decided a change to Now sent from here: a refusal is told. */
    _settled(what, settlement) {
        this._sentNotice?.dismiss();
        this._sentNotice = null;
        const applied = settlement.outcome?.status === 'applied';
        if (what === this._adding) {
            if (applied) {
                this._added();
            } else {
                this._adding = null;
                this._notices.show('Shared task was not added',
                    'The queue changed or the request expired. Your draft is retained; review it before retrying.');
            }
        } else if (!applied) {
            this._notices.show(`Could not ${what.doing}`, refusal(settlement.outcome?.reason));
        } else if (what.completes) {
            this._applied = settlement.command;
        }
        this._render();
    }

    /**
     * The service changed before the receipt for a change to Now sent from
     * here was seen, and it can no longer be known.
     */
    _lost(what) {
        this._sentNotice?.dismiss();
        this._sentNotice = null;
        if (this._adding === what) this._adding = null;
        this._notices.show(`Could not confirm: ${what.doing}`,
            'The server\'s answer could not be confirmed. Check the queue before trying again.');
        this._render();
    }

    /** The task the entry named is in: empty it, and close the menu it was typed in. */
    _added() {
        const {draft} = this._adding;
        this._adding = null;
        if (this._menu.clearDraft(draft)) this.menu.close();
    }

    /** Only the server can offer to undo in a shared queue: see view.js. */
    _completed(task) {
        if (this._state?.sync) return;
        this._undo.make({id: task.id, title: task.title});
        this._offerInNotice(task);
    }

    /**
     * Keep the notice in step with the offer to undo: it goes with the offer
     * it makes. The server can withhold its offer when it applies a
     * completion, so one sent from here is told once its offer first stands.
     */
    _tellOffer(undo) {
        if (this._doneNotice && this._doneNotice.id !== undo?.id) {
            this._doneNotice.dismiss();
            this._doneNotice = null;
        }
        const offered = this._state?.sync?.undo?.command;
        if (!offered || offered !== this._applied) return;
        this._applied = null;
        this._offerInNotice(undo);
    }

    /**
     * The menu shows the offer to undo while it is open; a completion made
     * from a shortcut is offered where the user is looking instead.
     */
    _offerInNotice({id, title}) {
        if (this.menu.isOpen) return;
        this._doneNotice?.dismiss();
        this._doneNotice = {id, ...this._notices.show('Done', title,
            {label: 'Undo', activate: () => this._undoComplete(id)})};
    }
});
