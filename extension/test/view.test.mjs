// What the top bar shows for what the service said.
import assert from 'node:assert/strict';
import {test} from 'node:test';
import {view} from '../queue-focus@queuefocus.org/view.js';

const NOW = 1_000_000;
const state = (current = null, extra = {}) => ({current, now: [], side: [], next: [], later: [], ...extra});
const task = (extra = {}) => ({id: 1, title: 'task', tag: null, started_at: NOW, paused_at: null, ...extra});
const show = (current, extra = {}) => view({state: state(current), now: NOW, ...extra});

test('the panel says what is known: nothing yet, no service, no task, or the task', () => {
    assert.equal(view({state: undefined, now: NOW}).title, '…');
    assert.equal(view({state: null, now: NOW}).title, 'queue-focus');
    assert.equal(show(null).title, 'no task');
    assert.equal(show(task({title: 'write it'})).title, 'write it');
    assert.deepEqual([undefined, null, state()].map(s => view({state: s, now: NOW}).running), [false, false, true]);
});

test('without a service there is still a whole view to draw', () => {
    const {task: current, side, undo, syncLine, panelClock, cardClock, nextMinute, accent} = view({state: null, now: NOW});
    assert.deepEqual({current, side, undo, syncLine, panelClock, cardClock, nextMinute, accent}, {
        current: null, side: [], undo: null, syncLine: null, panelClock: null, cardClock: null, nextMinute: null, accent: 'none',
    });
});

test('the clock counts minutes, then hours, and never less than nothing', () => {
    const at = seconds => show(task({started_at: NOW - seconds})).cardClock;
    assert.deepEqual([0, 59, 60, 3599, 3600, 3720, 36000].map(at), ['0m', '0m', '1m', '59m', '1h00', '1h02', '10h00']);
    assert.equal(at(-30), '0m', 'a clock ahead of the service\'s');
});

test('a clock is due again at its next minute, and a still one never', () => {
    const due = (seconds, extra) => show(task({started_at: NOW - seconds, ...extra})).nextMinute;
    assert.equal(due(0), 60);
    assert.equal(due(59), 1);
    assert.equal(due(60), 60);
    assert.equal(due(90, {paused_at: NOW - 10}), null);
    assert.equal(show(task({started_at: null})).nextMinute, null);
    assert.equal(show(null).nextMinute, null);
});

test('a paused task keeps the time it had, marked on either side', () => {
    const paused = show(task({started_at: NOW - 600, paused_at: NOW - 300}));
    assert.equal(paused.panelClock, '❚❚ 5m');
    assert.equal(paused.cardClock, '5m ❚❚');
    assert.equal(paused.paused, true);
});

test('the app\'s settings take the clock off the panel, not off the card', () => {
    const {panelClock, cardClock, nextMinute} = show(task(), {showTimer: false});
    assert.equal(panelClock, null);
    assert.equal(cardClock, '0m');
    assert.equal(nextMinute, 60);
});

test('Now can change unless the service says not', () => {
    const available = sync => view({state: state(null, {sync}), now: NOW}).focusAvailable;
    assert.equal(available(undefined), true, 'not shared');
    assert.equal(available({focus_available: true, state: 'offline', pending: 3}), true);
    assert.equal(available({focus_available: false, state: 'online', pending: 0}), false);
    // A service older than the extension leaves it to the older rule.
    assert.equal(available({state: 'online', pending: 0}), true);
    assert.equal(available({state: 'online', pending: 1}), false);
    assert.equal(available({state: 'offline', pending: 0}), false);
});

test('the sync line is the service\'s, or an older one\'s message', () => {
    const line = sync => view({state: state(null, {sync}), now: NOW}).syncLine;
    assert.equal(line({summary: 'Synced', message: null}), 'Synced');
    assert.equal(line({message: 'Bad token.'}), 'Bad token.');
    assert.equal(line({message: null}), '');
    assert.equal(line(undefined), null);
});

test('a shared queue offers only what the server does', () => {
    const completed = {id: 7, title: 'here'};
    const undo = {command: 'c', task: 9, title: 'shared', remaining: 5};
    const offer = sync => view({state: state(null, {sync}), completed, now: NOW}).undo;
    assert.deepEqual(offer(undefined), {key: completed, id: 7, title: 'here'});
    assert.equal(offer({undo: null}), null);
    assert.deepEqual(offer({undo}), {key: 'c', id: 9, title: 'shared'});
});
