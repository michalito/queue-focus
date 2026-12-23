// The top bar's menu: a focus card for the current task on the left, and on
// the right quick add over what runs beside it, Side. Next and Later are left
// to the Queue and Board views.
//
// It is built once and changed in place, so what the user is typing, pointing
// at or has key focus on stays as it is while the queue changes under it.
// It draws what view.js worked out, and only says what the user asked for.
import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import Pango from 'gi://Pango';
import St from 'gi://St';

import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import * as PopupMenu from 'resource:///org/gnome/shell/ui/popupMenu.js';
import {PAUSE_GLYPH} from './view.js';

const {CENTER, END} = Clutter.ActorAlign;

function label(text, styleClass, props = {}) {
    return new St.Label({text, style_class: styleClass, y_align: CENTER, ...props});
}

/**
 * One line of text, never wrapped. It asks for the width of its text, so
 * whatever holds it grows to fit, and the ellipsis is only for when there is
 * no more room to give.
 */
export function oneLine(actor) {
    actor.clutter_text.ellipsize = Pango.EllipsizeMode.END;
    return actor;
}

function button(text, styleClass, onClick, props = {}) {
    const b = new St.Button({label: text, style_class: styleClass, can_focus: true, ...props});
    b.connect('clicked', onClick);
    return b;
}

/**
 * A button that stays while what it is for changes. A press that began before
 * the change was for what the button showed then, and asks for nothing when
 * it is let go: it would land on a task the user never chose.
 */
class LastingButton {
    constructor(text, styleClass, onClick, props = {}) {
        this._keyHeld = false;
        this._outdated = false;
        this.actor = button(text, styleClass, () => {
            if (!this._outdated) onClick();
            this._outdated = false;
        }, props);
        this.actor.connect('notify::pressed', () => {
            if (this.actor.pressed) this._outdated = false;
        });
        // From Shell 49 `pressed` says nothing of a key. One that repeats is
        // still the same press.
        this.actor.connect('key-press-event', () => {
            if (!this._keyHeld) this._outdated = false;
            this._keyHeld = true;
            return Clutter.EVENT_PROPAGATE;
        });
        const letGo = () => {
            this._keyHeld = false;
            return Clutter.EVENT_PROPAGATE;
        };
        this.actor.connect('key-release-event', letGo);
        this.actor.connect('key-focus-out', letGo);
    }

    /** What the button is for is no longer what it was. */
    changed() {
        if (this._keyHeld || this.actor.pressed) this._outdated = true;
    }
}

function row(styleClass, children, props = {}) {
    const box = new St.BoxLayout({style_class: styleClass, ...props});
    for (const child of children) box.add_child(child);
    return box;
}

/** Shell 48 still spells the orientation as a boolean. */
function column(styleClass, children, props = {}) {
    const box = row(styleClass, children, props);
    if ('orientation' in box) box.orientation = Clutter.Orientation.VERTICAL;
    else box.vertical = true;
    return box;
}

function showTag(chip, tag) {
    chip.visible = !!tag;
    if (!tag) return;
    chip.text = tag === 'work' ? 'W' : 'P';
    chip.style_class = `qf-chip qf-chip-${tag}`;
}

/** Whether a control takes the pointer and the keyboard's way round the menu. */
function setUsable(control, usable) {
    control.reactive = usable;
    control.can_focus = usable;
}

/**
 * A Side task with its actions, shown while the pointer or key focus is on
 * it. Hidden, they still take their room, so revealing them moves nothing.
 */
class SideCard {
    constructor(asks) {
        this._task = null;
        this._chip = label('', 'qf-chip');
        this._title = oneLine(label('', 'qf-side-title', {x_expand: true}));
        this._promote = button('↑', 'qf-act', () => asks.promote(this._task), {accessible_name: 'Make current'});
        const done = button('✓', 'qf-act', () => asks.complete(this._task), {accessible_name: 'Done'});
        const actions = row('qf-side-actions', [this._promote, done], {y_align: CENTER, opacity: 0});
        this.actor = row('qf-side-card', [this._chip, this._title, actions], {reactive: true, track_hover: true});
        const reveal = () => {
            const shown = this.actor.hover || this._promote.has_key_focus() || done.has_key_focus();
            actions.opacity = shown ? 255 : 0;
        };
        this.actor.connect('notify::hover', reveal);
        for (const b of [this._promote, done]) {
            b.connect('key-focus-in', reveal);
            b.connect('key-focus-out', reveal);
        }
    }

    update(task, focusAvailable) {
        this._task = task;
        showTag(this._chip, task.tag);
        this._title.text = task.title;
        setUsable(this._promote, focusAvailable);
    }
}

export class QueueMenu {
    /**
     * Fill `popup`, the panel button's menu. `asks` is told what the user
     * asked for: `complete(task)`, `promote(task)`, `togglePause()`,
     * `undo(id)`, `add(draft)`, `show(view)` and `start()`.
     */
    constructor(popup, asks) {
        this._popup = popup;
        this._asks = asks;
        // What the menu shows: the current task, the completion that can be
        // undone, and Side's tasks, with a card for each id.
        this._task = null;
        this._undo = null;
        this._sideTasks = null;
        this._sideAvailable = null;
        this._cards = new Map();
        this._focusId = 0;
        this._left = this._focusColumn();
        this._right = this._queueColumn();
        // The width each column is held to while the menu is open.
        this._floors = new Map();
        this._content = row('qf-columns', [this._left, this._right], {x_expand: true});
        // One inert item holds the whole layout; the menu's own keyboard
        // navigation still works between the focusable actors inside it.
        const item = new PopupMenu.PopupBaseMenuItem({reactive: false, can_focus: false, style_class: 'qf-menu'});
        item.add_child(this._content);
        popup.addMenuItem(item);
    }

    /**
     * Draw `view`, for a menu that is open. `adding` is whether the draft was
     * sent and its task is not in yet: it is kept as it is until then, and
     * cannot be sent again.
     */
    update(view, adding) {
        const {task, accent, paused, focusAvailable, undo} = view;
        const keys = global.stage.get_key_focus();
        const focused = !!keys && this._content.contains(keys);
        this._holdWidths();

        const otherTask = task?.id !== this._task?.id;
        const otherUndo = undo?.key !== this._undo?.key;
        if (otherTask) this._done.changed();
        if (otherTask || paused !== !!this._task?.paused_at) this._pause.changed();
        if (otherUndo) this._undoButton.changed();
        this._task = task;
        this._undo = undo;

        this._card.style_class = `qf-card qf-accent-${accent}`;
        showTag(this._cardTag, task?.tag);
        this._cardPaused.visible = paused;
        this._cardHint.visible = !task;
        this._cardHint.text = view.running
            ? 'Nothing in Now.\nPick one from Side →\nor add one with !' : 'The service is not running.';
        this._cardTitle.visible = !!task;
        this._cardTitle.text = task?.title ?? '';
        this._cardClock.visible = view.cardClock !== null;
        this._cardClock.text = view.cardClock ?? '';
        this._cardClock.style_class = paused ? 'qf-card-clock qf-card-clock-paused' : 'qf-card-clock';

        this._actions.visible = !!task;
        this._done.actor.style_class = `qf-btn qf-primary qf-accent-${accent}`;
        this._pause.actor.label = paused ? '▶ Resume' : `${PAUSE_GLYPH} Pause`;
        setUsable(this._done.actor, focusAvailable);
        setUsable(this._pause.actor, focusAvailable);
        this._start.visible = !view.running;

        this._undoRow.visible = !!undo;
        this._undoText.text = undo ? `Done · ${undo.title}` : '';

        this._syncLine.visible = view.syncLine !== null;
        this._syncLine.text = view.syncLine ?? '';

        this._entry.clutter_text.editable = !adding;
        // Side cards take a wash of the current task's accent, like the card.
        this._list.style_class = `qf-list qf-accent-${accent}`;
        this._list.visible = view.running;
        this._updateSide(view.side, focusAvailable);

        // Key focus is on a button for the sake of its task or its offer too:
        // when that goes the entry takes it, and never a button that would
        // act on another.
        const now = global.stage.get_key_focus();
        const on = part => !!now && part.contains(now);
        if (focused && (!on(this._content) || (otherTask && on(this._actions)) || (otherUndo && on(this._undoRow))))
            this._entry.grab_key_focus();
    }

    /** The menu was opened and drawn: fit what it holds, and take what is typed. */
    opened() {
        for (const col of [this._left, this._right]) col.style = null;
        this._floors.clear();
        this._capWidth();
        // The shell moves key focus itself while it opens a menu.
        this._cancelFocus();
        this._focusId = GLib.idle_add(GLib.PRIORITY_DEFAULT, () => {
            this._focusId = 0;
            if (this._popup.isOpen) this._entry.grab_key_focus();
            return GLib.SOURCE_REMOVE;
        });
    }

    get draft() { return this._entry.get_text(); }
    set draft(draft) { this._entry.set_text(draft); }

    /** The task `draft` named is in. Whether the draft was still that, and was cleared. */
    clearDraft(draft) {
        if (this.draft !== draft) return false;
        this.draft = '';
        return true;
    }

    /** The actors go with the panel button's menu. */
    destroy() { this._cancelFocus(); }

    _cancelFocus() {
        if (this._focusId) GLib.source_remove(this._focusId);
        this._focusId = 0;
    }

    // ---- widths -----------------------------------------------------------

    /**
     * While the menu is open no column gets narrower, whatever leaves it.
     * Holding only the total would let a shorter current title redistribute
     * the space, and move Done and Pause under the pointer. Called before a
     * change, with the columns as they were drawn.
     */
    _holdWidths() {
        if (!this._popup.isOpen) return;
        const scale = St.ThemeContext.get_for_stage(global.stage).scale_factor;
        for (const col of [this._left, this._right]) {
            // Two changes can come before the next frame. A column not laid
            // out since the last reports its uncapped natural width.
            if (!col.has_allocation() || col.width <= (this._floors.get(col) ?? 0)) continue;
            this._floors.set(col, col.width);
            // As a style, not as the actor's min_width: a forced request is
            // used as it stands, and one below what the content asks for is
            // an error the shell does not survive. A style is settled with
            // the content.
            col.style = `min-width: ${col.width / scale}px;`;
        }
    }

    /**
     * Keep the menu on the screen: it is as wide as its titles, and nothing
     * upstream limits that. The panel button limits the menu's height on every
     * open, replacing its style, so the width goes in after it.
     */
    _capWidth() {
        const {actor} = this._popup;
        const workArea = Main.layoutManager.getWorkAreaForMonitor(Main.layoutManager.primaryIndex);
        const scale = St.ThemeContext.get_for_stage(global.stage).scale_factor;
        // The shell keeps a menu its arrow's rise away from either edge.
        const edges = 2 * actor.get_theme_node().get_length('-arrow-rise') + actor.margin_left + actor.margin_right;
        const maxWidth = Math.floor((workArea.width - edges) / scale);
        actor.style = `${actor.style ?? ''} max-width: ${maxWidth}px;`;
    }

    // ---- the columns ------------------------------------------------------

    /** Left: the current task as a card, its actions, and the view buttons. */
    _focusColumn() {
        this._done = new LastingButton('✓ Done', 'qf-btn qf-primary',
            () => this._asks.complete(this._task), {x_expand: true});
        this._pause = new LastingButton('', 'qf-btn qf-secondary',
            () => this._asks.togglePause(), {x_expand: true});
        this._actions = row('qf-actions', [this._done.actor, this._pause.actor]);
        this._start = button('Start the service', 'qf-btn qf-secondary', () => this._asks.start());

        // The one line that is not a task but a report on one, arriving
        // under a pointer that has just pressed Done. It takes the width
        // the column has and asks for none, so it cannot move the menu.
        // Both requests are forced together: on its own either could
        // cross the text's, which the shell does not survive.
        this._undoText = oneLine(label('', 'qf-undo-text', {x_expand: true, min_width: 0, natural_width: 0}));
        this._undoButton = new LastingButton('↶ Undo', 'qf-undo-btn', () => this._asks.undo(this._undo.id));
        this._undoRow = row('qf-undo', [this._undoText, this._undoButton.actor]);

        this._syncLine = label('', 'qf-sync-status', {x_expand: true});
        this._syncLine.clutter_text.line_wrap = true;
        this._syncLine.clutter_text.line_wrap_mode = Pango.WrapMode.WORD_CHAR;

        return column('qf-left', [
            this._currentCard(), this._actions, this._start, this._undoRow, this._syncLine, this._footer(),
        ]);
    }

    /** The current task, washed with its tag's accent: NOW, title, clock. */
    _currentCard() {
        this._cardTag = label('', 'qf-chip');
        this._cardPaused = label('PAUSED', 'qf-paused', {x_expand: true, x_align: END});
        this._cardHint = label('', 'qf-card-empty', {y_expand: true});
        this._cardTitle = oneLine(new St.Label({style_class: 'qf-card-title'}));
        this._cardClock = label('', 'qf-card-clock', {y_expand: true, y_align: END});
        this._card = column('qf-card', [
            row('qf-card-head', [label('NOW', 'qf-section'), this._cardTag, this._cardPaused]),
            this._cardHint, this._cardTitle, this._cardClock,
        ]);
        return this._card;
    }

    /** The view buttons along the bottom of the left column. */
    _footer() {
        const open = (text, view, styleClass = 'qf-open-btn', props = {}) =>
            button(text, styleClass, () => this._asks.show(view), props);
        return row('qf-footer', [
            open('Queue', 'queue'),
            open('Board', 'board'),
            open('⚙', 'settings', 'qf-open-btn qf-gear', {x_expand: true, x_align: END, accessible_name: 'Settings'}),
        ], {y_expand: true, y_align: END});
    }

    /** Right: the quick-add entry, then Side. */
    _queueColumn() {
        this._entry = new St.Entry({
            hint_text: 'Add…  !now  #w #p  @later @side',
            x_expand: true,
            style_class: 'qf-entry',
            can_focus: true,
        });
        this._entry.clutter_text.connect('activate', () => this._asks.add(this.draft));

        const empty = label('Nothing on the side.\nAdd one with @side.', 'qf-side-empty-text', {x_align: CENTER});
        empty.clutter_text.line_alignment = Pango.Alignment.CENTER;
        this._sideEmpty = new St.Bin({style_class: 'qf-side-empty', child: empty, x_expand: true});
        this._side = column('qf-side', [this._sideEmpty]);
        this._list = column('qf-list', [label('SIDE', 'qf-section qf-list-head'), this._side], {x_expand: true});
        const scroll = new St.ScrollView({
            style_class: 'qf-scroll',
            hscrollbar_policy: St.PolicyType.NEVER,
            vscrollbar_policy: St.PolicyType.AUTOMATIC,
            overlay_scrollbars: true,
            x_expand: true,
        });
        scroll.child = this._list;
        return column('qf-right', [this._entry, scroll], {x_expand: true});
    }

    /** One card for each task, in order; a task that stays keeps its card. */
    _updateSide(tasks, focusAvailable) {
        // The minute and the sync status pass without a change to Side, which
        // can hold a great many tasks.
        if (tasks === this._sideTasks && focusAvailable === this._sideAvailable) return;
        this._sideTasks = tasks;
        this._sideAvailable = focusAvailable;
        const gone = new Set(this._cards.keys());
        for (const [i, task] of tasks.entries()) {
            gone.delete(task.id);
            let card = this._cards.get(task.id);
            if (!card) {
                card = new SideCard(this._asks);
                this._cards.set(task.id, card);
                this._side.insert_child_at_index(card.actor, i);
            } else if (this._side.get_child_at_index(i) !== card.actor) {
                this._side.set_child_at_index(card.actor, i);
            }
            card.update(task, focusAvailable);
        }
        for (const id of gone) {
            this._cards.get(id).actor.destroy();
            this._cards.delete(id);
        }
        this._sideEmpty.visible = tasks.length === 0;
    }
}
