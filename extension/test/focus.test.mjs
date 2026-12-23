// Drive the shipped focus-command module without a bus or GNOME actors.
import assert from 'node:assert/strict';
import {test} from 'node:test';
import {FocusCommands, refusal} from '../queue-focus@queuefocus.org/focus.js';

function tracker() {
    const told = [];
    const focus = new FocusCommands({
        settled: (what, settlement) => told.push(['settled', what, settlement.outcome.status]),
        lost: what => told.push(['lost', what]),
    });
    return {focus, told};
}

const refused = command => ({command, outcome: {status: 'rejected', reason: {code: 'conflict'}}});
const applied = command => ({command, outcome: {status: 'applied', revision: 7}});
const status = (settlement, focus_command = null) => ({
    state: 'online', focus_command, last_focus_settlement: settlement,
});

test('a refused change is told once, whether its event or the status comes first', () => {
    for (const order of [['event', 'status'], ['status', 'event']]) {
        const {focus, told} = tracker();
        focus.sent('promote', 'Make it current');
        focus.status(status(null, 'promote'));
        for (const way of order) {
            if (way === 'event') focus.settle(refused('promote'));
            else focus.status(status(refused('promote')));
        }
        assert.deepEqual(told, [['settled', 'Make it current', 'rejected']], order.join(' then '));
    }
});

test('an applied change settles too, and the status repeating it later settles nothing', () => {
    const {focus, told} = tracker();
    focus.sent('pause', 'Pause it');
    focus.settle(applied('pause'));
    focus.status(status(applied('pause')));
    assert.deepEqual(told, [['settled', 'Pause it', 'applied']]);
});

test('a receipt for a change sent by another client settles nothing here', () => {
    const {focus, told} = tracker();
    focus.sent('mine', 'Mine');
    focus.settle(refused('theirs'));
    focus.status(status(refused('theirs')));
    assert.deepEqual(told, []);
});

test('a receipt that came before the answer naming its command settles it at once', () => {
    const {focus, told} = tracker();
    focus.status(status(applied('quick')));
    focus.sent('quick', 'Quick');
    assert.deepEqual(told, [['settled', 'Quick', 'applied']]);
});

test('after the service changed, its first status settles, keeps or lets go of each change', () => {
    const {focus, told} = tracker();
    focus.sent('decided', 'Decided');
    focus.sent('waiting', 'Waiting');
    focus.sent('unseen', 'Unseen');
    focus.disconnected();
    focus.status(status(refused('decided'), 'waiting'));
    assert.deepEqual(told, [['settled', 'Decided', 'rejected'], ['lost', 'Unseen']]);
    // Only the first status after the change lets go; the one still waited on stays.
    focus.status(status(refused('decided'), null));
    assert.equal(told.length, 2);
    focus.settle(applied('waiting'));
    assert.deepEqual(told.at(-1), ['settled', 'Waiting', 'applied']);
});

test('a service that does not say what it waits on lets go of nothing', () => {
    const {focus, told} = tracker();
    focus.sent('older', 'Older');
    focus.disconnected();
    focus.status({state: 'online'});
    assert.deepEqual(told, []);
    focus.settle(refused('older'));
    assert.deepEqual(told, [['settled', 'Older', 'rejected']]);
});

test('a refusal is put in words, and one this version does not know still is', () => {
    assert.equal(refusal({code: 'conflict'}), 'The queue changed on another device.');
    assert.equal(refusal({code: 'expired'}), 'The request expired before it could be confirmed.');
    assert.equal(refusal({code: 'missing_task'}), 'The task no longer exists.');
    assert.match(refusal({code: 'capacity'}), /refused it/);
    assert.match(refusal(undefined), /refused it/);
});

test('a change sent before the screen locked is told by the indicator that comes after', () => {
    const told = [];
    const focus = new FocusCommands();
    focus.attach({settled: what => told.push(['first', what]), lost: () => {}});
    focus.sent('promote', 'make it current');
    focus.sent('add', 'add a draft');
    focus.detach();
    assert.deepEqual(focus.untold, ['make it current', 'add a draft']);
    // Decided while nobody listened, kept in the status the next one reads.
    focus.attach({
        settled: (what, settlement) => told.push(['second', what, settlement.outcome.status]),
        lost: what => told.push(['lost', what]),
    });
    focus.status(status(refused('promote'), null));
    assert.deepEqual(told, [
        ['second', 'make it current', 'rejected'],
        ['lost', 'add a draft'],
    ]);
});

test('a queue no longer shared lets go of everything it waited on', () => {
    const {focus, told} = tracker();
    focus.status(status(null, 'add'));
    focus.sent('add', 'Add');
    // The service came back standalone: its state has no sync status.
    focus.status(null);
    assert.deepEqual(told, [['lost', 'Add']]);
    focus.settle(applied('add'));
    assert.equal(told.length, 1, 'and it is told once');
});

test('a command named late is held against the last status seen', () => {
    const {focus, told} = tracker();
    focus.status(status(refused('late')));
    focus.sent('late', 'Named late');
    assert.deepEqual(told, [['settled', 'Named late', 'rejected']]);
});

test('a receipt that settles a change while nobody tells is told by whoever comes next', () => {
    const told = [];
    const focus = new FocusCommands();
    focus.attach({settled: () => told.push('first'), lost: () => {}});
    // The refusal is in hand before the answer naming the change, which
    // comes once the indicator has gone.
    focus.status(status(refused('late')));
    focus.detach();
    focus.sent('late', {doing: 'make it current'});
    assert.deepEqual(told, []);
    assert.deepEqual(focus.untold, [{doing: 'make it current'}], 'settled, and still to be told');
    focus.attach({settled: (what, s) => told.push(['second', what, s.outcome.status]), lost: () => {}});
    focus.status(status(refused('late')));
    assert.deepEqual(told, [['second', {doing: 'make it current'}, 'rejected']]);
});

test('a status that comes with nobody to tell keeps what waits to be told', () => {
    const told = [];
    const focus = new FocusCommands();
    focus.attach({settled: () => {}, lost: () => {}});
    focus.status(status(refused('late')));
    focus.detach();
    focus.sent('late', {doing: 'make it current'});
    focus.status(status(refused('late')));
    focus.attach({settled: (what) => told.push(what), lost: () => {}});
    focus.status(status(refused('late')));
    assert.deepEqual(told, [{doing: 'make it current'}]);
});
