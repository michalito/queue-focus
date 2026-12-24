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
import {LocalUndo} from './undo.js';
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
        // The add sent from the menu's entry whose task is not in yet.
        this._adding = null;
        // Notices that something else can end: a completion's, with the key of
        // the offer it makes, and the one that says a change waits for the
        // server. The server takes one change to Now at a time, so there is
        // one of each.
        this._doneNotice = null;
        this._sentNotice = null;
        this._tick = null;
        this._localUndo = new LocalUndo(timers, () => this._render());
        this._notices = new Notices(APP_NAME, APP_ICON);
        this._flash = new FlashOverlay();
        this._focus = focus;

        this._buildPanel();
        this._menu = new QueueMenu(this.menu, {
            complete: task => this._complete(task),
            promote: task => this._promote(task),
            togglePause: () => this._togglePause(),
            undo: offer => this._undoComplete(offer),
            add: draft => this._add(draft),
            show: name => {
                this.showView(name);
                this.menu.close();
            },
            start: () => this._connection.refresh(),
        });
        this.menu.connect('open-state-changed', (_menu, open) => {
            // It is only drawn while it is open.
            if (open) this._render({opening: true});
        });
        this._render();

        this._focus.attach({
            settled: (what, settlement) => this._settled(what, settlement),
            lost: what => this._lost(what),
            offered: undo => this._offerInNotice({key: undo.command, id: undo.task, title: undo.title}),
            adopted: what => this._adopt(what),
        });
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
        this._localUndo.end();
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
            this._localUndo.end();
        }
        this._render();
    }

    /** Draw everything as it stands now. Whatever changes it, this is all that follows. */
    _render({opening = false} = {}) {
        const shown = view({
            state: this._state,
            showTimer: this._showTimer,
            completed: this._localUndo.task,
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
        if (opening) this._menu.open(shown, this._adding !== null);
        else if (this.menu.isOpen) this._menu.update(shown, this._adding !== null);
        // The notice goes with the offer it makes.
        if (this._doneNotice && this._doneNotice.key !== shown.undo?.key) {
            this._doneNotice.dismiss();
            this._doneNotice = null;
        }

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
            if (toggled) this._localUndo.end();
        });
    }

    /** Make a listed task the current one. */
    _promote(task) {
        this._change('Promote', [task.id], {doing: `make ${quoted(task.title)} current`},
            () => this._localUndo.end());
    }

    /** Take an offer to undo, unless another has taken its place. */
    _undoComplete({key, id, title}) {
        // The service only knows the task, which may have been completed again.
        if (this._shown.undo?.key !== key) return;
        this._change('UndoComplete', [id], {doing: `undo completing ${quoted(title)}`}, ([undone]) => {
            if (!undone) this._notices.show('Nothing to undo', 'The queue changed since.');
            this._localUndo.end();
        });
    }

    /** Add the task a draft names; the entry keeps the draft until it is in. */
    _add(draft) {
        const text = draft.trim();
        if (!text || this._adding) return;
        this._adding = {doing: `add ${quoted(text)}`, draft};
        // An empty bucket leaves it to the service: wherever Settings says, or
        // an empty Now when the queue is this device's own.
        this._change('Add', [text, ''], this._adding, () => {
            this._localUndo.end();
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
     * which stays with the extension until there is an indicator again. A
     * plain failure that comes then is told to nobody.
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
            if (error?.pendingCommand) this._focus.sentLate(error.pendingCommand, what);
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

    /**
     * A change sent before the screen was locked still waits. A draft goes
     * back in the entry to wait there, unless there is a newer one.
     */
    _adopt(what) {
        if (what.draft === undefined || this._adding || this._menu.draft) return;
        this._adding = what;
        this._menu.draft = what.draft;
        this._render();
    }

    /** The task the entry named is in: empty it, and close the menu it was typed in. */
    _added() {
        const {draft} = this._adding;
        this._adding = null;
        if (this._menu.clearDraft(draft)) this.menu.close();
    }

    /** Only the server can offer to undo in a shared queue: see view.js. */
    _completed({id, title}) {
        if (this._state?.sync) return;
        const completed = {id, title};
        this._localUndo.make(completed);
        this._offerInNotice({key: completed, ...completed});
    }

    /**
     * The menu shows the offer to undo while it is open. With the menu shut,
     * as after the shortcut, it is made where the user is looking instead.
     */
    _offerInNotice(offer) {
        if (this.menu.isOpen) return;
        this._doneNotice?.dismiss();
        this._doneNotice = {key: offer.key, ...this._notices.show('Done', offer.title,
            {label: 'Undo', activate: () => this._undoComplete(offer)})};
    }
});
