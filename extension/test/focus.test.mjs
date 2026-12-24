// Drive the shipped focus-command module without a bus or GNOME actors.
import assert from 'node:assert/strict';
import {test} from 'node:test';
import {FocusCommands, refusal} from '../queue-focus@queuefocus.org/focus.js';

function tracker() {
    const told = [];
    // `as` says who was told, for a test with more than one to tell.
    const observers = (...as) => ({
        settled: (what, settlement) => told.push([...as, 'settled', what, settlement.outcome.status]),
        lost: what => told.push([...as, 'lost', what]),
        offered: offer => told.push([...as, 'offered', offer]),
        adopted: what => told.push([...as, 'adopted', what]),
    });
    return {focus: new FocusCommands(observers()), told, observers};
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
    const {focus, told, observers} = tracker();
    focus.sent('promote', 'make it current');
    focus.sent('add', 'add a draft');
    focus.detach();
    // Decided while nobody listened, kept in the status the next one reads.
    focus.attach(observers('second'));
    assert.deepEqual(told.splice(0), [['second', 'adopted', 'make it current'], ['second', 'adopted', 'add a draft']]);
    focus.status(status(refused('promote'), null));
    assert.deepEqual(told, [
        ['second', 'settled', 'make it current', 'rejected'],
        ['second', 'lost', 'add a draft'],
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
    const {focus, told, observers} = tracker();
    // The refusal is in hand before the answer naming the change, which
    // comes once the indicator has gone.
    focus.status(status(refused('late')));
    focus.detach();
    focus.sentLate('late', 'make it current');
    // Nor does a status that comes with nobody to tell lose it.
    focus.status(status(refused('late')));
    assert.deepEqual(told, []);
    focus.attach(observers('second'));
    focus.status(status(refused('late')));
    assert.deepEqual(told, [['second', 'adopted', 'make it current'], ['second', 'settled', 'make it current', 'rejected']]);
});

test('an answer that comes once the next indicator is there is adopted before it is settled', () => {
    const {focus, told, observers} = tracker();
    focus.detach();
    focus.attach(observers('second'));
    focus.status(status(refused('late')));
    focus.sentLate('late', 'add a draft');
    assert.deepEqual(told, [['second', 'adopted', 'add a draft'], ['second', 'settled', 'add a draft', 'rejected']]);
});

test('an answer that comes after the status that decided it unseen lets go of it', () => {
    for (const [name, sync, kinds] of [
        ['decided and forgotten', status(applied('newer'), null), ['adopted', 'lost']],
        ['no longer shared', null, ['adopted', 'lost']],
        ['still waited on', status(applied('newer'), 'late'), ['adopted']],
        ['an older service', {state: 'online'}, ['adopted']],
    ]) {
        const {focus, told, observers} = tracker();
        focus.detach();
        focus.attach(observers());
        focus.status(sync);
        focus.sentLate('late', 'add a draft');
        assert.deepEqual(told.map(([kind]) => kind), kinds, name);
    }
});

test('a late answer lets go of nothing but its own change', () => {
    const {focus, told, observers} = tracker();
    focus.detach();
    focus.attach(observers());
    focus.status(status(null, null));
    focus.sent('newer', 'pause it');
    focus.sentLate('late', 'add a draft');
    assert.deepEqual(told, [['adopted', 'add a draft'], ['lost', 'add a draft']]);
    focus.settle(applied('newer'));
    assert.deepEqual(told.at(-1), ['settled', 'pause it', 'applied']);
});

test('an answer that comes before the first status waits for it', () => {
    const {focus, told, observers} = tracker();
    // Seen before the lock, this says nothing of what was sent since.
    focus.status(status(null, null));
    focus.detach();
    focus.attach(observers());
    focus.sentLate('late', 'add a draft');
    assert.deepEqual(told.splice(0), [['adopted', 'add a draft']]);
    focus.status(status(null, 'late'));
    assert.deepEqual(told, []);
});

const undo = command => ({command, task: 7, title: 'done', remaining: 5});

test('a completion sent from here is offered to be undone once, when the offer first stands', () => {
    const {focus, told} = tracker();
    const complete = {doing: 'complete it', completes: true};
    focus.sent('complete', complete);
    // Applied while the server withholds the offer, as when it is offline.
    focus.status(status(applied('complete')));
    assert.deepEqual(told.splice(0), [['settled', complete, 'applied']]);
    for (const offer of [undo('complete'), null, undo('complete')])
        focus.status({...status(applied('complete')), undo: offer});
    assert.deepEqual(told, [['offered', undo('complete')]]);
});

test('an offer is told after its receipt, whichever way that comes', () => {
    for (const way of ['event', 'status', 'late']) {
        const {focus, told} = tracker();
        const offered = {...status(way === 'event' ? null : applied('complete')), undo: undo('complete')};
        if (way === 'late') focus.status(offered);
        focus.sent('complete', {completes: true});
        if (way !== 'late') focus.status(offered);
        if (way === 'event') focus.settle(applied('complete'));
        assert.deepEqual(told.map(([kind]) => kind), ['settled', 'offered'], way);
    }
});

test('an offer that stands only after the screen was locked is told after', () => {
    const {focus, told, observers} = tracker();
    focus.sent('complete', {completes: true});
    focus.status(status(applied('complete')));
    focus.detach();
    focus.attach(observers('second'));
    focus.status({...status(applied('complete')), undo: undo('complete')});
    assert.deepEqual(told.slice(1), [['second', 'offered', undo('complete')]]);
});

test('no offer is told for a refusal, another change, or a completion made elsewhere', () => {
    const {focus, told} = tracker();
    focus.sent('refused', {completes: true});
    focus.status({...status(refused('refused')), undo: undo('refused')});
    focus.sent('promote', {doing: 'promote'});
    focus.status({...status(applied('promote')), undo: undo('promote')});
    focus.status({...status(applied('elsewhere')), undo: undo('elsewhere')});
    assert.deepEqual(told.map(([kind]) => kind), ['settled', 'settled']);
});
