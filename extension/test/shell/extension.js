// Test-only extension loaded alongside the shipped extension in a disposable
// GNOME Shell. No production handlers or actors are replaced: the test is the
// service on one side (service.js) and the user on the other (topbar.js).
import Clutter from 'gi://Clutter';
import Gio from 'gi://Gio';
import GLib from 'gi://GLib';
import Shell from 'gi://Shell';
import St from 'gi://St';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';
import {Service, unixNow} from './service.js';
import {TopBar, UUID, styled} from './topbar.js';

const check = (value, message) => { if (!value) throw new Error(message); };
const command = digit => `${digit.repeat(8)}-${digit.repeat(4)}-4${digit.repeat(3)}-8${digit.repeat(3)}-${digit.repeat(12)}`;
const refused = id => ({command: id, outcome: {status: 'rejected', reason: {code: 'conflict'}}});
const applied = id => ({command: id, outcome: {status: 'applied', revision: 2}});

export default class ShellTest extends Extension {
    enable() {
        this._sources = new Set();
        this._service = new Service();
        this._bar = new TopBar();
        this._run().then(() => this._result({ok: true})).catch(error => {
            logError(error);
            this._result({ok: false, error: error.message, stack: error.stack});
        });
    }

    disable() {
        for (const id of this._sources) GLib.source_remove(id);
        this._sources.clear();
        this._service.destroy();
    }

    _result(result) {
        GLib.file_set_contents(GLib.getenv('QF_SHELL_TEST_RESULT'), JSON.stringify(result));
    }

    // ---- waiting ------------------------------------------------------------

    _wait(predicate, description) {
        return new Promise((resolve, reject) => {
            const deadline = GLib.get_monotonic_time() + 10_000_000;
            const id = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 20, () => {
                try {
                    if (predicate()) {
                        this._sources.delete(id);
                        resolve();
                        return GLib.SOURCE_REMOVE;
                    }
                    if (GLib.get_monotonic_time() > deadline) throw new Error(`Timed out: ${description}`);
                } catch (error) {
                    this._sources.delete(id);
                    reject(error);
                    return GLib.SOURCE_REMOVE;
                }
                return GLib.SOURCE_CONTINUE;
            });
            this._sources.add(id);
        });
    }

    /** Long enough for what was just said to arrive and be laid out. */
    _settle(ms = 250) {
        return new Promise(resolve => {
            const id = GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => {
                this._sources.delete(id);
                resolve();
                return GLib.SOURCE_REMOVE;
            });
            this._sources.add(id);
        });
    }

    // ---- the user -----------------------------------------------------------

    /**
     * Move a virtual pointer over an actor.
     * Where the actor is only means something once the layout it is part of
     * has caught up with the change that came before, so wait for that.
     */
    async _point(actor) {
        await this._wait(() => {
            for (let a = actor; a && a !== global.stage; a = a.get_parent())
                if (!a.has_allocation()) return false;
            return true;
        }, 'the actor under the pointer is laid out');
        this._mouse ??= Clutter.get_default_backend().get_default_seat()
            .create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE);
        const [x, y] = actor.get_transformed_position();
        const [w, h] = actor.get_transformed_size();
        this._mouse.notify_absolute_motion(GLib.get_monotonic_time(), x + w / 2, y + h / 2);
        // Headless Mutter may constrain the first virtual motion while the
        // device is initialized. Wait for its real position before clicking.
        await this._wait(() => {
            const [px, py] = global.get_pointer();
            if (Math.abs(px - (x + w / 2)) <= 1 && Math.abs(py - (y + h / 2)) <= 1) return true;
            this._mouse.notify_absolute_motion(GLib.get_monotonic_time(), x + w / 2, y + h / 2);
            return false;
        }, 'virtual pointer reaches the actor');
    }

    /** Press and release over an actor, or what is under it there. */
    async _press(actor) {
        await this._point(actor);
        this._mouseButton(Clutter.ButtonState.PRESSED);
        this._mouseButton(Clutter.ButtonState.RELEASED);
    }

    _mouseButton(state) {
        this._mouse.notify_button(GLib.get_monotonic_time(), Clutter.BUTTON_PRIMARY, state);
    }

    /**
     * Press a control, let `change` come while it is held, and release it.
     * `change` returns once what it did is shown.
     */
    async _hold(control, change) {
        await this._point(control);
        await this._wait(() => this._bar.usable(control), `"${control.label}" can be seen and used`);
        this._mouseButton(Clutter.ButtonState.PRESSED);
        await this._wait(() => control.pressed, 'the control is held');
        await change();
        this._mouseButton(Clutter.ButtonState.RELEASED);
        await this._settle();
    }

    /** Press a control, once it can be seen and used with the pointer on it. */
    async _click(control) {
        await this._point(control);
        await this._wait(() => this._bar.usable(control), `"${control.label ?? control.style_class}" can be seen and used`);
        await this._press(control);
    }

    /** As `_hold`, with a key, for long enough after the change that it repeats. */
    async _holdKey(keyval, control, change) {
        control.grab_key_focus();
        await this._wait(() => this._bar.usable(control), `"${control.label}" can be seen and used`);
        await this._pressKey(keyval);
        await change();
        await this._settle(900);
        this._key(keyval, Clutter.KeyState.RELEASED);
        await this._settle();
    }

    /** Press a key and leave it down, once the menu has had the press. */
    async _pressKey(keyval) {
        const {menu} = this._bar;
        let had = false;
        const id = menu.connect('captured-event', (_actor, event) => {
            had ||= event.type() === Clutter.EventType.KEY_PRESS && event.get_key_symbol() === keyval;
            return Clutter.EVENT_PROPAGATE;
        });
        this._key(keyval, Clutter.KeyState.PRESSED);
        await this._wait(() => had, 'the key press arrives');
        menu.disconnect(id);
    }

    _key(keyval, state) {
        this._keyboard ??= Clutter.get_default_backend().get_default_seat()
            .create_virtual_device(Clutter.InputDeviceType.KEYBOARD_DEVICE);
        this._keyboard.notify_keyval(GLib.get_monotonic_time(), keyval, state);
    }

    /** Press keys together, as a shortcut is. */
    _keys(...keyvals) {
        for (const keyval of keyvals) this._key(keyval, Clutter.KeyState.PRESSED);
        for (const keyval of [...keyvals].reverse()) this._key(keyval, Clutter.KeyState.RELEASED);
    }

    /** The global shortcut that completes the current task, menu or no menu. */
    _completeShortcut() { this._keys(Clutter.KEY_Super_L, Clutter.KEY_Control_L, Clutter.KEY_q); }

    /** Turn the shipped extension off, as locking the screen does, or on again. */
    async _enabled(on) {
        global.settings.set_strv('enabled-extensions', on ? [this.uuid, UUID] : [this.uuid]);
        if (on) await this._wait(() => ![null, '…', 'queue-focus'].includes(this._bar.title), 'the top bar shows the queue');
        else await this._wait(() => !this._bar.button, 'the extension is off');
    }

    /** Save the stage as a PNG when the run asks for pictures. */
    async _shot(name) {
        const dir = GLib.getenv('QF_SHELL_TEST_SHOTS');
        if (!dir) return;
        // Let the pending relayout and the hover it may reveal land first.
        await this._settle(300);
        const file = Gio.File.new_for_path(`${dir}/${name}.png`);
        const stream = file.replace(null, false, Gio.FileCreateFlags.NONE, null);
        await new Promise((resolve, reject) => {
            new Shell.Screenshot().screenshot(false, stream, (shooter, res) => {
                try {
                    shooter.screenshot_finish(res);
                    resolve();
                } catch (error) {
                    reject(error);
                }
            });
        });
        stream.close(null);
    }

    // ---- the tests ------------------------------------------------------------

    async _run() {
        await this._service.start();
        // Start the actual extension only after the service owns its bus name.
        await this._enabled(true);
        // A fresh Shell starts in Overview, which captures panel presses. Until
        // its startup animation is over it ignores a request to hide.
        await this._wait(() => !Main.layoutManager._startingUp, 'the shell has started');
        Main.overview.hide();
        await this._wait(() => !Main.overview.visible, 'desktop is ready for pointer interaction');
        // A new pointer comes in from the corner, over Activities, which takes
        // an open menu's place as in any menu bar: bring it in before one is.
        await this._point(this._bar.titleLabel);
        await this._drafts();
        await this._steady();
        await this._held();
        await this._menu();
        await this._widths();
        await this._shared();
        await this._sharedUndo();
        await this._flashes();
        await this._offWhileOpen();
    }

    /** What is typed survives the service going away, and is sent only once. */
    async _drafts() {
        const {_bar: bar, _service: service} = this;
        const draft = 'preserve this draft';
        bar.open();
        bar.write(draft, {enter: true});
        await this._wait(() => service.adds.length === 1, 'first add reaches the service');
        check(service.adds[0].text === draft && service.adds[0].bucket === '',
            'the draft was submitted, for the service to place');
        bar.enter();

        // Lose the actual bus owner while Add is unresolved. The entry must be
        // given back with its draft.
        service.stop({announced: true});
        await this._wait(() => bar.start, 'the menu offers to start the service');
        check(bar.draft === draft && !bar.locked, 'disconnect retained the draft');
        check(service.adds.length === 1, 'pending Enter did not submit twice');

        await service.start();
        await this._wait(() => !bar.start, 'the top bar reconnects');
        service.answerAdd(0);
        service.queue.add('after the old answer', 'side');
        service.changed();
        await this._wait(() => bar.side.includes('after the old answer'), 'late reply and fresh change drain');
        check(bar.draft === draft, 'obsolete success did not clear draft');
        check(bar.isOpen, 'obsolete success did not close menu');

        // A new explicit submission succeeds and clears the entry.
        bar.enter();
        await this._wait(() => service.adds.length === 2, 'the draft can be sent again');
        service.answerAdd(1);
        await this._wait(() => !bar.isOpen, 'successful add closes menu');
        bar.open();
        check(bar.draft === '', 'successful add clears draft');

        // Disable while another request is pending, then deliver its reply.
        bar.write('discard with extension', {enter: true});
        await this._wait(() => service.adds.length === 3, 'last add pending');
        await this._enabled(false);
        service.answerAdd(2);
        await this._enabled(true);
        check(service.adds.length === 3, 'no automatic add replay');
    }

    /** What the user has in hand stays as it is while the queue changes under it. */
    async _steady() {
        const {_bar: bar, _service: service} = this;
        const q = service.queue;
        const keys = () => global.stage.get_key_focus();
        q.tasks = [];
        q.add('Current', 'now', 'work');
        const first = q.add('First', 'side'), second = q.add('Second', 'side');
        service.changed();
        bar.open();
        await this._wait(() => bar.side.join() === 'First,Second' && bar.entry.contains(keys()),
            'an opened menu takes what is typed');

        // The caret and the selection, when another client changes the queue.
        const text = bar.entry.clutter_text;
        bar.write('hello world');
        text.set_selection(5, 8);
        const selected = () => text.get_selection() === ' wo';
        check(selected(), 'part of the draft is selected');
        q.add('Third', 'side');
        service.changed();
        await this._wait(() => bar.side.length === 3, 'the change is shown');
        await this._settle();
        check(selected() && bar.entry.contains(keys()), 'the selection stays through another client\'s change');

        // Cards follow their tasks: the pointer's stays revealed as it moves,
        // and key focus stays on the button of the task it was on.
        const {card, done, actions} = bar.sideCard('Second');
        done.grab_key_focus();
        await this._wait(() => actions.opacity === 255, 'key focus reveals the actions');
        q.tasks = [q.current, ...['Third', 'Second', 'First'].map(title => q.tasks.find(t => t.title === title))];
        service.changed();
        await this._wait(() => bar.side.join() === 'Third,Second,First', 'the new order is shown');
        check(bar.sideCard('Second').card === card && keys() === done, 'key focus stays with its task');
        q.tasks.find(t => t.id === second).title = 'Second, renamed';
        service.changed();
        await this._wait(() => bar.side.join() === 'Third,Second, renamed,First', 'the new title is shown');
        // When that task goes, the entry has the keys: the next Enter must
        // not complete the task that took its place.
        q.complete(second);
        service.changed();
        await this._wait(() => bar.side.join() === 'Third,First', 'the task leaves');
        check(bar.entry.contains(keys()), 'key focus goes to the entry');
        check(!bar.sideCard('First').actions.contains(keys()), 'and to no other task');
        check(q.tasks.some(t => t.id === first), 'which is still there');

        // The offer to undo runs out by itself, under someone typing.
        await this._click(bar.sideCard('Third').done);
        await this._wait(() => bar.undoText === 'Done · Third', 'undo is offered');
        text.grab_key_focus();
        text.set_selection(5, 8);
        await this._wait(() => !bar.undo, 'the offer runs out');
        check(selected() && bar.entry.contains(keys()), 'and leaves the selection');

        // The offer to undo ends with the service, which alone remembers it.
        bar.write('');
        await this._click(bar.sideCard('First').done);
        await this._wait(() => bar.undoText === 'Done · First', 'undo is offered');
        service.stop();
        await this._wait(() => bar.start, 'the service is gone');
        check(!bar.undo, 'and the offer with it');
        await service.start();
        await this._wait(() => !bar.start, 'the service is back');
        check(!bar.undo, 'without the offer');
        bar.close();

        // A shortcut with nothing to complete says so, and one that is
        // refused says why: there is no menu open to show it.
        q.tasks = [];
        service.changed();
        await this._wait(() => bar.title === 'no task', 'the queue is empty');
        this._completeShortcut();
        await this._wait(() => bar.notices('Nothing in Now').length === 1, 'nothing to complete is told');
    }

    /**
     * A press counts for what the button was for when it began. Another client
     * can change that while the button or the key is held, and a press let go
     * after must not reach a task the user never chose.
     */
    async _held() {
        const {_bar: bar, _service: service} = this;
        const q = service.queue;
        const keys = () => global.stage.get_key_focus();
        q.tasks = [];
        q.add('Alpha', 'now');
        for (const title of ['Bravo', 'Charlie', 'Delta', 'Echo', 'Foxtrot', 'Golf']) q.add(title, 'next');
        q.add('Side', 'side');
        service.changed();
        await this._wait(() => bar.title === 'Alpha', 'a queue to press on');
        bar.open();
        const asked = service.calls.length;
        const next = title => async () => {
            q.complete(q.current.id);
            service.changed();
            await this._wait(() => bar.cardTitle === title, 'another client completes the current task');
        };
        await this._hold(bar.done, next('Bravo'));
        await this._hold(bar.pause, next('Charlie'));
        // Dragged off the button and back on, it is still the same press.
        await this._hold(bar.done, async () => {
            await next('Delta')();
            await this._point(bar.pause);
            await this._point(bar.done);
        });
        const toggled = async () => {
            const was = bar.pause.label;
            q.togglePause();
            service.changed();
            await this._wait(() => bar.pause.label !== was, 'another client pauses or resumes');
        };
        await this._hold(bar.pause, toggled);
        // Nor is it another press for a key tapped meanwhile.
        await this._hold(bar.pause, async () => {
            await toggled();
            this._keys(Clutter.KEY_Shift_L);
            await this._settle(100);
        });
        // A held key repeats, into whatever has key focus next.
        const adds = service.adds.length;
        const waiting = 'a draft in waiting @later';
        bar.write(waiting);
        for (const key of [Clutter.KEY_Return, Clutter.KEY_space]) await this._holdKey(key, bar.pause, toggled);
        await this._holdKey(Clutter.KEY_Return, bar.done, next('Echo'));
        await this._holdKey(Clutter.KEY_space, bar.done, next('Foxtrot'));
        await this._holdKey(Clutter.KEY_space, bar.pause, async () => {
            await toggled();
            bar.done.grab_key_focus();
            bar.pause.grab_key_focus();
        });
        // Key focus can have left before the change, and come back after.
        await this._holdKey(Clutter.KEY_space, bar.done, async () => {
            bar.view('Queue').grab_key_focus();
            await next('Golf')();
            bar.done.grab_key_focus();
        });
        check(service.adds.length === adds && bar.draft === waiting, 'nor does a held key reach the draft');

        // The key that opened the menu is not for what is in it, even if the
        // last draft was sent with it, and it was let go once that had
        // closed the menu.
        bar.entry.grab_key_focus();
        await this._pressKey(Clutter.KEY_Return);
        await this._wait(() => service.adds.length === adds + 1, 'Return sends the draft');
        service.answerAdd(adds);
        await this._wait(() => !bar.isOpen, 'the draft is in, and the menu closed');
        this._key(Clutter.KEY_Return, Clutter.KeyState.RELEASED);
        await this._settle();
        bar.open();
        bar.write(waiting);
        bar.close();
        bar.button.grab_key_focus();
        this._key(Clutter.KEY_Return, Clutter.KeyState.PRESSED);
        await this._wait(() => bar.isOpen && bar.entry.contains(keys()), 'Return opens the menu');
        await this._settle(900);
        this._key(Clutter.KEY_Return, Clutter.KeyState.RELEASED);
        await this._settle();
        check(service.adds.length === adds + 1 && bar.draft === waiting, 'the key that opened the menu sends nothing');
        // Pressed there, it is.
        bar.write('  ');
        this._key(Clutter.KEY_space, Clutter.KeyState.PRESSED);
        await this._wait(() => bar.draft.length > 4, 'a key held in the entry repeats');
        this._key(Clutter.KEY_space, Clutter.KeyState.RELEASED);
        bar.write('');
        check(service.calls.length === asked, `a press held through a change asks for nothing: ${JSON.stringify(service.calls.slice(asked))}`);

        // Key focus is as blind once the task has gone: the entry takes it. A
        // change of nothing but the button's own state leaves it.
        bar.pause.grab_key_focus();
        await toggled();
        check(bar.pause.contains(keys()), 'the same task keeps the key focus on its button');
        const hotel = q.add('Hotel', 'next');
        bar.done.grab_key_focus();
        await next('Hotel')();
        check(bar.entry.contains(keys()), 'another task does not inherit the key focus on Done');

        // The next press is for the task the button shows, by key or pointer.
        // Shift, held since before the last change, is no part of it.
        bar.pause.grab_key_focus();
        await this._pressKey(Clutter.KEY_Shift_L);
        await toggled();
        this._keys(Clutter.KEY_Return);
        this._key(Clutter.KEY_Shift_L, Clutter.KeyState.RELEASED);
        await this._wait(() => service.called('TogglePause').length === 1, 'a whole key press is taken');
        await this._settle();
        check(bar.pause.contains(keys()), 'pausing by key leaves the key focus on the button');
        this._keys(Clutter.KEY_space);
        await this._wait(() => service.called('TogglePause').length === 2, 'and the next one too');
        q.current.title = 'Hotel, renamed';
        service.changed();
        await this._wait(() => bar.cardTitle === 'Hotel, renamed', 'another client renames the task');
        await this._click(bar.done);
        await this._wait(() => bar.undoText === 'Done · Hotel, renamed', 'Hotel is completed, under its new name');
        const {name, args} = service.calls.at(-1);
        check(name === 'Complete' && args[0] === hotel, 'by its id, not as whatever is current');

        // The same holds for an offer to undo that another takes the place of.
        await this._hold(bar.undo, async () => {
            await this._completeOther('Side');
        });
        check(service.called('UndoComplete').length === 0, 'an offer pressed is not another one taken');
        bar.close();

        // A menu closed as soon as it opened does not take the keys after.
        bar.open();
        bar.close();
        await this._settle();
        check(!keys() || !bar.button.menu.actor.contains(keys()), 'a closed menu has no key focus');
        service.calls = [];
    }

    /** Complete a Side task from the menu's own button, the pointer being busy. */
    async _completeOther(title) {
        this._bar.sideCard(title).done.emit('clicked', 1);
        await this._wait(() => this._bar.undoText === `Done · ${title}`, 'the next completion takes the offer over');
    }

    /** The focus card and Side with a populated queue, driven by pointer and actors. */
    async _menu() {
        const {_bar: bar, _service: service} = this;
        const q = service.queue;
        const ci = 'CI run for main', landlord = 'Wait for landlord reply';
        q.tasks = [];
        q.add('Fix login redirect loop', 'now', 'work');
        q.add('Write release notes 0.2.0', 'next', 'work');
        q.add(ci, 'side', 'work');
        q.add(landlord, 'side', 'personal');
        q.add("Review a colleague's PR", 'next', 'work');
        q.current.started_at = unixNow() - 47 * 60;
        service.changeSettings({show_timer: true});
        service.changed();
        await this._wait(() => bar.clock === '47m', 'panel shows the clock');
        check(bar.title === 'Fix login redirect loop', 'panel shows the current title');

        // The clock pill pauses the clock instead of opening the menu.
        check(!bar.isOpen, 'menu starts closed');
        await this._click(bar.pill);
        await this._wait(() => service.called('TogglePause').length === 1, 'pill press reaches TogglePause');
        await this._wait(() => bar.clock === '❚❚ 47m', 'panel shows the paused clock');
        check(!bar.isOpen, 'pill press did not open the menu');
        check(bar.pill.has_style_class_name('qf-pill-paused'), 'paused pill is styled as such');

        // The rest of the panel button opens the menu as before.
        await this._press(bar.titleLabel);
        await this._wait(() => bar.isOpen, 'title press opens the menu');
        await this._wait(() => bar.cardClock === '47m ❚❚', 'card clock trails the pause glyph');
        check(bar.done && bar.pause && bar.entry, 'the menu offers Done, Resume and quick add');
        for (const view of ['Queue', 'Board', '⚙']) check(bar.view(view), `the menu opens ${view}`);
        check(bar.side.join() === [ci, landlord].join(), 'Side is listed, and Next is left to the Queue and Board views');
        check(bar.headings.join() === 'NOW,PAUSED,SIDE', `the menu lists Now as one task, then Side: ${bar.headings}`);
        const side = bar.sideCard(ci);
        await this._point(side.card);
        await this._wait(() => side.card.hover, 'pointer hovers the side card');
        check(side.actions.opacity === 255, 'hover reveals the actions');
        await this._shot('menu-paused');

        // Resume from the menu.
        await this._click(bar.pause);
        await this._wait(() => service.called('TogglePause').length === 2, 'pause button reaches TogglePause');
        await this._wait(() => bar.cardClock === '47m', 'card clock resumes');

        // A task completed while an add is under way can be undone too, and
        // the add goes on.
        const adds = service.adds.length;
        bar.write('slow add @later', {enter: true});
        await this._wait(() => service.adds.length === adds + 1, 'slow add reaches the service');
        check(service.adds.at(-1).text === 'slow add @later', 'with its marker');
        await this._click(bar.sideCard(ci).done);
        await this._wait(() => bar.undoText === `Done · ${ci}` && !bar.side.includes(ci),
            'completion during an add is shown, and offers undo');
        check(bar.draft === 'slow add @later', 'and leaves the draft');
        await this._click(bar.undo);
        await this._wait(() => service.called('UndoComplete').length === 1 && q.list('side').length === 2,
            'undo during an add reaches the service');
        await this._settle();
        check(!bar.undo && bar.notices('Done').length === 0, 'and takes the offer back');
        service.answerAdd(adds);
        await this._wait(() => !bar.isOpen, 'slow add finishes');
        bar.open();
        await this._wait(() => bar.side.includes(ci), 'the task is back on the side');

        // Done on a Side card: the menu offers to undo, no notification.
        await this._click(bar.sideCard(ci).done);
        await this._wait(() => bar.undoText === `Done · ${ci}`, 'menu offers undo');
        check(bar.notices('Done').length === 0, 'completion from the open menu shows no notification');
        check(!bar.side.includes(ci), 'the done task left the list');
        // Definitive service failures are told, and leave the offer intact.
        const failed = async (method, press) => {
            service.failing.set(method, `fixture: ${method} was not saved`);
            await press();
            await this._wait(() => bar.notices(`fixture: ${method} was not saved`).length === 1, `a failed ${method} is told`);
            service.failing.clear();
        };
        await failed('TogglePause', () => this._click(bar.pause));
        await failed('Promote', () => this._click(bar.sideCard(landlord).promote));
        const landlordId = q.list('side').find(t => t.title === landlord).id;
        check(service.called('Promote').at(-1).args[0] === landlordId, 'the task pressed is the one promoted');
        await this._settle();
        check(bar.undoText === `Done · ${ci}`, 'failures preserve undo');
        await this._point(bar.sideCard(landlord).card);
        await this._shot('menu-undo');
        await this._click(bar.undo);
        await this._wait(() => service.called('UndoComplete').length === 2, 'undo reaches UndoComplete');
        await this._wait(() => !bar.undo && bar.side.includes(ci), 'undo restores the task');

        // Done on the card completes the current task; promoting drops the offer.
        await this._click(bar.done);
        await this._wait(() => bar.undoText === 'Done · Fix login redirect loop', 'card done offers undo');
        check(bar.title === 'Write release notes 0.2.0', 'the head of Next was pulled into Now');
        await this._click(bar.sideCard(landlord).promote);
        await this._wait(() => bar.title === landlord && !bar.undo,
            'promotion makes the task current and withdraws undo');
        check(bar.cardTitle === landlord && !bar.side.includes(landlord), 'the card and Side follow it');
        check(bar.dot.has_style_class_name('qf-dot-personal'), 'dot follows the current tag');

        // The gear opens Settings and closes the menu.
        await this._click(bar.view('⚙'));
        await this._wait(() => service.called('Show').some(c => c.args[0] === 'settings'), 'gear shows settings');
        await this._wait(() => !bar.isOpen, 'view buttons close the menu');

        // From a shortcut, with the menu closed, undo is offered in a notification.
        this._completeShortcut();
        await this._wait(() => bar.notices('Done').length === 1, 'shortcut completion notifies');
        check(bar.notices('Done')[0].body === landlord, 'naming the task');
        bar.open();
        await this._wait(() => bar.undoText === `Done · ${landlord}`, 'the menu offers it too, once opened');
        await this._click(bar.undo);
        await this._wait(() => bar.title === landlord && bar.notices('Done').length === 0,
            'undo takes the notification with the offer');
        bar.close();
        this._completeShortcut();
        await this._wait(() => bar.notices('Done').length === 1, 'completed once more');
        const [undo] = bar.notices('Done')[0].actions;
        undo.activate();
        await this._wait(() => bar.title === landlord && bar.notices('Done').length === 0,
            'the notification undoes it too');
        // And only once: completed again, the task has another offer.
        this._completeShortcut();
        await this._wait(() => bar.notices('Done').length === 1, 'and once more again');
        const undone = service.called('UndoComplete').length;
        undo.activate();
        await this._settle();
        check(service.called('UndoComplete').length === undone, 'an old action does not take a new offer');
        bar.notices('Done')[0].actions[0].activate();
        await this._wait(() => bar.title === landlord, 'its own does');
    }

    /**
     * Titles are shown whole and on one line: the panel button and the menu
     * grow sideways to fit them, and only a title the screen has no room for
     * is cut short — without moving the clock, squeezing anything else on the
     * panel, or taking the menu off the monitor.
     */
    async _widths() {
        const {_bar: bar, _service: service} = this;
        const q = service.queue;
        const monitor = Main.layoutManager.primaryMonitor;
        const {_leftBox: left, _centerBox: center, _rightBox: right} = Main.panel;
        const activities = Main.panel.statusArea.activities.container;
        check(left.get_child_at_index(0) === activities && left.get_child_at_index(1) === bar.button.container,
            'the indicator sits beside Activities');
        const natural = actor => actor.get_preferred_width(-1)[1];
        const left_of = actor => actor.get_transformed_position()[0];
        const right_of = actor => left_of(actor) + actor.get_transformed_size()[0];
        const middle = actor => left_of(actor) + actor.get_transformed_size()[0] / 2;
        const cut = l => l.clutter_text.get_layout().is_ellipsized();
        const lines = l => l.clutter_text.get_layout().get_line_count();
        const menu = bar.menu;
        // Whatever the title does, the rest of the panel stays as it was.
        const panelIntact = when => {
            check(Math.abs(middle(center) - (monitor.x + monitor.width / 2)) <= 1, `${when}: the clock stays in the middle`);
            check(activities.width === natural(activities), `${when}: Activities keeps its width`);
            check(right.width === natural(right), `${when}: the right of the panel keeps its width`);
            check(right_of(left) <= left_of(center) && right_of(center) <= left_of(right),
                `${when}: the panel's boxes do not overlap`);
        };
        const onScreen = (actor, what) => check(left_of(actor) >= monitor.x && right_of(actor) <= monitor.x + monitor.width,
            `${what} is on the monitor (${left_of(actor)}..${right_of(actor)} of ${monitor.width})`);
        const show = async (current, side) => {
            q.tasks = [];
            q.add(current, 'now', 'work');
            for (const title of side) q.add(title, 'side', 'personal');
            service.changed();
            await this._wait(() => bar.title === current, 'panel shows the new title');
            await this._settle();
        };

        // Short titles: the menu is the size the design drew.
        const ci = 'CI run for main';
        await show('Fix login redirect loop', [ci]);
        bar.open();
        await this._settle();
        const drawn = menu.width;
        check(bar.titleLabels.length === 2 && bar.titleLabels.every(l => !cut(l) && lines(l) === 1), 'short titles are whole');
        panelIntact('short');
        onScreen(menu, 'short: the menu');

        // Long ones, arriving while the menu is open: everything grows to fit.
        const long = 'Reconcile the payments export with the ledger totals';
        const longSide = 'Wait for the landlord to confirm the lease dates';
        await show(long, [longSide, ci]);
        check(!cut(bar.titleLabel) && bar.titleLabel.width >= natural(bar.titleLabel.clutter_text),
            'the panel shows a long title whole');
        check(bar.titleLabels.length === 3, 'the card and both Side cards carry a title');
        for (const l of bar.titleLabels) {
            check(!cut(l) && lines(l) === 1, `"${l.text}" is whole and on one line`);
            check(l.width >= natural(l.clutter_text), `"${l.text}" has the width it asks for`);
        }
        check(menu.width > drawn, `the menu grew to fit (${drawn} -> ${menu.width})`);
        panelIntact('long');
        onScreen(menu, 'long: the menu');
        const {card} = bar.sideCard(longSide);
        await this._point(card);
        await this._wait(() => card.hover, 'pointer hovers the long side card');
        await this._shot('menu-long');

        // A title no screen has room for is the one case that is cut short:
        // the panel stops it at the clock and the menu stays on the monitor.
        const absurd = Array.from({length: 32}, (_v, i) => `word${i} and`).join(' ').slice(0, 256);
        await show(absurd, [absurd]);
        check(cut(bar.titleLabel), 'a title that would reach the clock is cut short');
        check(left.width < natural(left), 'by the panel, which gives the left box no more than that');
        check(bar.titleLabels.length === 2 && bar.titleLabels.every(l => cut(l) && lines(l) === 1),
            'a title wider than the screen is cut short, never wrapped');
        panelIntact('absurd');
        onScreen(menu, 'absurd: the menu');
        check(menu.width <= monitor.width, 'the menu is no wider than the monitor');
        await this._shot('menu-absurd');

        // Changed and the method reply can both redraw before a layout frame.
        for (const extra of ['one', 'two']) {
            q.add(extra, 'side');
            service.changed();
        }
        await this._wait(() => bar.side.length === 3, 'both changes are shown');
        await this._settle();
        onScreen(menu, 'consecutive oversized changes: the menu');
        onScreen(bar.done, 'consecutive oversized changes: Done');
        onScreen(bar.pause, 'consecutive oversized changes: Pause');

        await this._click(bar.pause);
        await this._wait(() => bar.cardClock.endsWith('❚❚') && bar.clock.startsWith('❚❚'), 'pause the oversized current task');
        await this._settle();
        onScreen(menu, 'oversized task paused: the menu');
        await show('Short current task', [absurd]);
        await this._click(bar.sideCard(absurd).promote);
        await this._wait(() => bar.title === absurd, 'promote the oversized Side task');
        await this._settle();
        onScreen(menu, 'oversized Side task promoted: the menu');

        // While it stays open the menu only grows, so nothing slides out from
        // under the pointer; closing it lets go of the width.
        const widest = menu.width;
        await show('Fix login redirect loop', [longSide, ci]);
        check(menu.width === widest, `the open menu kept its width (${widest} -> ${menu.width})`);
        panelIntact('short again');
        bar.close();
        bar.open();
        await this._settle();
        const reopened = menu.width;
        check(reopened < widest && reopened > drawn, `reopened, it fits what it holds (${drawn} < ${reopened} < ${widest})`);

        // Done on the card with the longest title: the column it widened
        // could narrow, and the offer to undo names that title in a column
        // too narrow for it. Neither may move the button beside the pointer.
        const before = left_of(bar.sideCard(ci).done);
        await this._click(bar.sideCard(longSide).done);
        await this._wait(() => bar.undo, 'menu offers undo for the long task');
        await this._settle();
        check(menu.width === reopened, `done left the menu its width (${reopened} -> ${menu.width})`);
        check(left_of(bar.sideCard(ci).done) === before, 'the next Done button stayed where it was');
        const [offer] = styled(menu, 'qf-undo-text');
        check(offer.text === `Done · ${longSide}` && cut(offer) && lines(offer) === 1,
            'the undo offer fits the column it is in');
        onScreen(menu, 'undo: the menu');
        await this._shot('menu-steady-undo');
        bar.close();
        bar.open();
        await this._settle();
        check(menu.width === drawn, `reopened, the menu is back to the size drawn (${menu.width} vs ${drawn})`);
        await this._click(bar.undo);
        await this._wait(() => !bar.undo && bar.side.includes(longSide), 'the offer is taken');
        bar.close();

        // A title that got shorter while the menu was closed leaves no width behind.
        await show(long, [longSide]);
        bar.open();
        await this._settle();
        check(menu.width > drawn, 'wide again');
        bar.close();
        await show('Fix login redirect loop', [ci]);
        bar.open();
        await this._settle();
        check(menu.width === drawn, `opened again, the menu fits the short titles (${menu.width} vs ${drawn})`);
        bar.close();

        await show(long, [ci]);
        q.add('Short next task', 'next');
        service.changed();
        bar.open();
        await this._settle();
        const edges = () => [bar.done, bar.pause].flatMap(control => [left_of(control), right_of(control)]);
        const stood = edges();
        await this._click(bar.done);
        await this._wait(() => bar.title === 'Short next task' && bar.undoText === `Done · ${long}`,
            'completing the long current task pulls the short next task');
        await this._settle();
        check(edges().every((edge, i) => Math.abs(edge - stood[i]) <= 1),
            `Done and Pause stay put after completing a long current task (${stood} -> ${edges()})`);
        onScreen(menu, 'short replacement: the menu');
        await this._click(bar.undo);
        await this._wait(() => bar.title === long && !bar.undo, 'undo brings the long task back');
        bar.close();
    }

    /** A shared queue: the server decides each change to Now, and says so by receipts. */
    async _shared() {
        const {_bar: bar, _service: service} = this;
        const q = service.queue;
        service.syncChanged();
        service.changed();
        bar.open();
        await this._wait(() => bar.syncLine === 'Synced', 'the sync line is the service\'s summary');
        check(bar.usable(bar.pill), 'the pill works while Now can change');

        const draft = '!pending shared draft';
        bar.write(draft);
        const submit = async id => {
            const count = service.adds.length;
            bar.enter();
            await this._wait(() => service.adds.length === count + 1, 'shared add reaches service');
            service.syncWaiting(id);
            service.answerAdd(count, id);
            await this._wait(() => bar.locked, 'pending draft is disabled');
            await this._wait(() => !bar.usable(bar.pill), 'focus_available disables the pill');
            bar.enter();
            await this._settle(50);
            check(service.adds.length === count + 1, 'pending draft cannot be resubmitted');
        };
        await submit(command('1'));
        bar.close();
        bar.open();
        check(bar.locked && bar.draft === draft, 'pending draft survives closing and reopening');
        // The menu goes on showing the queue while the draft waits.
        q.current.started_at = unixNow() - 5 * 60;
        q.add('arrived meanwhile', 'side');
        service.changed();
        await this._wait(() => bar.side.includes('arrived meanwhile') && bar.cardClock === '5m',
            'a waiting draft does not hold the menu still');
        for (const [name, control] of Object.entries({
            Done: bar.done, Pause: bar.pause, promote: bar.sideCard('arrived meanwhile').promote,
        })) check(!control.reactive && !control.can_focus, `${name} is off while Now cannot change`);
        check(bar.sideCard('arrived meanwhile').done.reactive, 'a Side task can still be completed');
        // The clock goes on by itself.
        q.current.started_at = unixNow() - 5 * 60 - 58;
        service.changed();
        await this._wait(() => bar.cardClock === '6m', 'and the clock passes its minute');
        // Deliberately omit CommandSettled: durable status is sufficient.
        service.syncChanged({last_focus_settlement: refused(command('1'))});
        await this._wait(() => !bar.locked, 'rejection releases pending draft');
        check([bar.done, bar.pause, bar.sideCard('arrived meanwhile').promote].every(c => c.reactive && c.can_focus),
            'and Now can be changed again');
        check(bar.draft === draft, 'rejected draft is retained');
        check(bar.notices('Shared task was not added').length === 1, 'and the refusal told');
        await submit(command('2'));
        bar.write('!changed while pending');
        service.syncChanged({last_focus_settlement: applied(command('2'))});
        await this._wait(() => !bar.locked, 'accepted receipt settles');
        check(bar.draft === '!changed while pending' && bar.isOpen, 'acceptance never clears different text');
        await submit(command('3'));
        service.syncChanged({last_focus_settlement: applied(command('3'))});
        await this._wait(() => !bar.isOpen, 'matching accepted draft closes menu');
        bar.open();
        check(bar.draft === '', 'matching accepted draft clears');

        // Only the server can offer to undo in a shared queue.
        q.add('queued completion has no undo', 'side');
        service.changed();
        await this._wait(() => bar.side.includes('queued completion has no undo'), 'shared queued task appears');
        await this._click(bar.sideCard('queued completion has no undo').done);
        await this._wait(() => !bar.side.includes('queued completion has no undo'), 'queued task completes');
        await this._settle();
        check(!bar.undo && bar.notices('Done').length === 0, 'a shared queued completion never offers local undo');
        bar.close();

        // A change to Now made from a shortcut with the menu shut, and refused:
        // a notification says it was sent, and gives way to one saying why it
        // was refused, told once though the receipt comes twice.
        const sent = () => bar.notices('Sent, waiting for confirmation');
        const heading = `Could not complete “${bar.title}”`;
        const complete = async id => {
            service.pending.set('CompleteCurrent', id);
            this._completeShortcut();
            await this._wait(() => sent().length === 1, 'with the menu shut, it says it was sent');
            service.pending.clear();
        };
        await complete(command('4'));
        // The event alone is enough, as the status alone was above.
        service.settled(refused(command('4')));
        await this._wait(() => bar.notices(heading).length === 1, 'the refusal is told');
        check(bar.notices(heading)[0].body === 'The queue changed on another device.', 'in its own words');
        check(sent().length === 0, 'and the sent notice gives way to it');
        service.syncChanged({last_focus_settlement: refused(command('4'))});
        await this._settle();
        check(bar.notices(heading).length === 1, 'told once');

        // A promotion from the open menu waits on the sync line, and its
        // refusal names it.
        bar.open();
        const target = 'refused promotion';
        q.add(target, 'side');
        service.changed();
        await this._wait(() => bar.side.includes(target), 'task to promote appears');
        service.pending.set('Promote', command('8'));
        await this._click(bar.sideCard(target).promote);
        await this._wait(() => service.called('Promote').at(-1)?.args[0] === q.list('side').at(-1).id, 'promotion reaches the service');
        await this._settle();
        service.pending.clear();
        check(sent().length === 0, 'with the menu open, no notification says it was sent');
        service.syncChanged({last_focus_settlement: refused(command('8'))});
        await this._wait(() => bar.notices(`Could not make “${target}” current`).length === 1, 'the refused promotion is told');
        bar.close();

        // The sent notice dismissed before the refusal comes is left alone:
        // touching it then would log an error from the extension.
        // The task has a title of its own, as notices expire on their own.
        q.current.title = 'dismissed';
        service.changed();
        await this._wait(() => bar.title === 'dismissed', 'a title to tell this refusal by');
        await complete(command('5'));
        sent()[0].destroy();
        service.syncChanged({last_focus_settlement: refused(command('5'))});
        await this._wait(() => bar.notices('Could not complete “dismissed”').length === 1, 'the refusal after a dismissed notice is told');

        // Locking the screen disables the extension while a completion waits,
        // and the refusal comes meanwhile: the top bar after tells it.
        await complete(command('6'));
        await this._enabled(false);
        service.syncChanged({last_focus_settlement: refused(command('6'))});
        await this._enabled(true);
        await this._wait(() => bar.notices('Could not complete “dismissed”').length === 1, 'the refusal decided while locked is told after');

        // The screen locks after a quick add is sent and before the service
        // replies: the reply that names it comes to a connection already gone,
        // and the refusal is still told after.
        const late = '!added as the screen locked';
        bar.open();
        const asked = service.adds.length;
        bar.write(late, {enter: true});
        await this._wait(() => service.adds.length === asked + 1, 'quick add reaches the service');
        await this._enabled(false);
        service.answerAdd(asked, command('7'));
        await this._settle();
        service.syncChanged({last_focus_settlement: refused(command('7'))});
        await this._enabled(true);
        await this._wait(() => bar.notices('Shared task was not added').length === 1, 'the late-named refusal is told');
        bar.open();
        check(bar.draft === late && !bar.locked, 'and the draft is there to try again');

        // The service replies only once the screen is unlocked again.
        const again = service.adds.length;
        bar.enter();
        await this._wait(() => service.adds.length === again + 1, 'the draft is sent again');
        await this._enabled(false);
        service.syncWaiting(command('f'));
        await this._enabled(true);
        service.answerAdd(again, command('f'));
        bar.open();
        await this._wait(() => bar.draft === late && bar.locked, 'a draft named late goes back to wait in the entry');
        service.syncChanged({last_focus_settlement: refused(command('f'))});
        await this._wait(() => !bar.locked, 'and is given back when it is refused');
        check(bar.draft === late, 'as it was');

        // Unlocked while the server still has it, the draft waits as before.
        await submit(command('d'));
        await this._enabled(false);
        await this._enabled(true);
        bar.open();
        check(bar.draft === late && bar.locked, 'a draft that waits is kept across the lock');
        service.syncChanged({last_focus_settlement: applied(command('d'))});
        await this._wait(() => !bar.isOpen, 'its receipt settles it');
        bar.open();
        check(bar.draft === '', 'and clears it');
        bar.close();

        // A shortcut the server cannot take now is refused in the service's
        // words, rather than doing nothing.
        const wait = 'wait for sync before changing Now or the timer';
        service.syncChanged({state: 'offline', focus_available: false});
        await this._settle();
        service.failing.set('CompleteCurrent', wait);
        this._completeShortcut();
        await this._wait(() => bar.notices(wait).length === 1, 'a shortcut that cannot be taken says why');
        service.failing.clear();
        service.syncChanged();

        // The device leaves the shared queue while a draft waits: no receipt
        // will come, so the draft is given back.
        bar.open();
        await this._settle();
        bar.write('!never decided');
        await submit(command('9'));
        service.sync = undefined;
        service.changed();
        await this._wait(() => bar.syncLine === null, 'the queue is standalone again');
        await this._wait(() => !bar.locked, 'a draft no receipt can come for is given back');
        check(bar.draft === '!never decided', 'as it was');
        check(bar.notices('Could not confirm: add “!never decided”').length === 1, 'and that is told');
        bar.write('');
        bar.close();
    }

    /** The server's offer to undo is shown for as long as the status carries it. */
    async _sharedUndo() {
        const {_bar: bar, _service: service} = this;
        const q = service.queue;
        q.tasks = [];
        q.add('Shared current', 'now');
        service.syncChanged();
        service.changed();
        await this._wait(() => bar.title === 'Shared current', 'a shared queue');
        const done = () => bar.notices('Done');
        const offer = (id, remaining) =>
            ({undo: {command: id, task: q.current.id, title: 'Shared current', remaining}, last_focus_settlement: applied(id)});
        const complete = async id => {
            service.pending.set('CompleteCurrent', id);
            this._completeShortcut();
            await this._wait(() => bar.notices('Sent, waiting for confirmation').length === 1, 'the completion is sent');
            service.pending.clear();
            service.syncWaiting(id);
        };
        const first = command('a'), second = command('b'), elsewhere = command('c');
        await complete(first);
        service.syncChanged(offer(first, 8));
        await this._wait(() => done().length === 1, 'an applied completion offers undo');
        check(done()[0].body === 'Shared current', 'naming the task');
        check(bar.notices('Sent, waiting for confirmation').length === 0, 'in place of the sent notice');

        // Another change withholds the offer until the server has it. The
        // completion is not told a second time when the offer comes back.
        service.syncChanged({...offer(first, 7), undo: null, pending: 1, focus_available: false});
        await this._wait(() => done().length === 0, 'the notification goes with the offer');
        service.syncChanged(offer(first, 6));
        await this._settle();
        check(done().length === 0, 'the completion is told once');
        bar.open();
        await this._wait(() => bar.undoText === 'Done · Shared current', 'the menu has the offer back');
        // An ordinary add leaves the server's offer to the server.
        const adds = service.adds.length;
        bar.write('plain @later', {enter: true});
        await this._wait(() => service.adds.length === adds + 1, 'an ordinary add');
        check(service.adds.at(-1).bucket === '', 'which the service places');
        service.answerAdd(adds);
        await this._wait(() => !bar.isOpen, 'is added at once');
        await this._settle();
        check(done().length === 0, 'and the completion is still told once');

        // The user takes the notification down before the offer ends.
        await complete(second);
        service.syncChanged(offer(second, 8));
        await this._wait(() => done().length === 1, 'the next completion is offered');
        done()[0].destroy();
        service.syncChanged({...offer(second, 0), undo: null});
        await this._settle();
        // The receipt can come while the server withholds its offer, as when
        // the connection drops: the completion is told when the offer stands.
        const lateOffer = command('e');
        await complete(lateOffer);
        service.syncChanged({...offer(lateOffer, 8), undo: null, state: 'offline', focus_available: false});
        await this._settle();
        check(done().length === 0, 'nothing to offer yet');
        service.syncChanged(offer(lateOffer, 5));
        await this._wait(() => done().length === 1, 'the offer is told once it stands');
        service.syncChanged();
        await this._wait(() => done().length === 0, 'and goes');
        // Also when the screen was locked in between.
        const lockedOffer = command('4');
        await complete(lockedOffer);
        service.syncChanged({...offer(lockedOffer, 8), undo: null, focus_available: false});
        await this._settle();
        await this._enabled(false);
        service.syncChanged(offer(lockedOffer, 5));
        await this._enabled(true);
        await this._wait(() => done().length === 1, 'an offer that stands after the lock is told');

        // The same task completed again elsewhere is another offer: the
        // notification for this one goes, and a press on it takes neither.
        const [stale] = done()[0].actions;
        service.syncChanged(offer(command('5'), 8));
        await this._wait(() => done().length === 0, 'the notification does not stay for another completion');
        const undone = service.called('UndoComplete').length;
        stale.activate();
        await this._settle();
        check(service.called('UndoComplete').length === undone, 'nor does its action undo that one');
        bar.open();
        await this._hold(bar.undo, async () => {
            service.syncChanged(offer(command('6'), 8));
            await this._settle();
        });
        check(service.called('UndoComplete').length === undone, 'the offer pressed is not another completion\'s');
        bar.close();
        // One made in the app's own window is not told here.
        service.syncChanged(offer(elsewhere, 8));
        await this._settle();
        check(done().length === 0, 'a completion made elsewhere is not told');
        bar.open();
        await this._wait(() => bar.undo, 'but can be undone from the menu');
        bar.close();
        service.sync = undefined;
        service.changed();
        await this._settle();
    }

    /**
     * The extension is turned off with its menu open just before the clock's
     * next minute: the closing menu must not leave a timer behind, which would
     * log an error once it reached the actors that went with it.
     */
    async _offWhileOpen() {
        const {_bar: bar, _service: service} = this;
        service.queue.tasks = [];
        service.queue.add('Clocked', 'now');
        service.queue.current.started_at = unixNow() - 57;
        service.changeSettings({show_timer: true});
        service.changed();
        await this._wait(() => bar.clock === '0m', 'the clock is shown');
        bar.open();
        await this._settle();
        await this._enabled(false);
        await this._settle(4000);
        await this._enabled(true);
    }

    /** Real compositor actors and timers, across both animation preferences. */
    async _flashes() {
        const settings = new Gio.Settings({schema_id: 'org.gnome.desktop.interface'});
        const original = settings.get_boolean('enable-animations');
        const forceAnimations = global.force_animations;
        // Software-rendered headless Shell inhibits animations independently
        // of the user preference. Exercise both branches of the real overlay.
        global.force_animations = true;
        try {
            for (const animations of [false, true]) {
                settings.set_boolean('enable-animations', animations);
                await this._wait(() => St.Settings.get().enable_animations === animations,
                    'animation preference reached St');
                for (const style of ['wash', 'wash2', 'edges', 'edgesSoft', 'topbar', 'topbarBeam']) {
                    this._service.flash({style, intensity: 'normal', palette: 'blue',
                        title: 'Compatibility reminder', timer: '1m'});
                    await this._wait(() => this._bar.flash, `${style} is drawn`);
                    await this._wait(() => !this._bar.flash, `${style} cleaned up with animations ${animations}`);
                }
            }
        } finally {
            settings.set_boolean('enable-animations', original);
            global.force_animations = forceAnimations;
        }
    }
}
