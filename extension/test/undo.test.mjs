// Drive the shipped offer to undo with timers the test fires by hand.
import assert from 'node:assert/strict';
import {test} from 'node:test';
import {LocalUndo} from '../queue-focus@queuefocus.org/undo.js';

function setup() {
    const pending = new Map();
    let id = 0;
    let expired = 0;
    const offer = new LocalUndo({
        schedule(ms, callback) {
            pending.set(++id, {ms, callback});
            return id;
        },
        cancel: timer => assert.ok(pending.delete(timer), 'only a pending timer is cancelled'),
    }, () => { expired++; });
    const runOut = () => {
        const [[timer, {callback}]] = pending;
        pending.delete(timer);
        callback();
    };
    return {offer, pending, runOut, expirations: () => expired};
}

test('an offer runs out by itself, and says so', () => {
    const {offer, pending, runOut, expirations} = setup();
    assert.equal(offer.task, null);
    offer.make({id: 1, title: 'one'});
    assert.deepEqual(offer.task, {id: 1, title: 'one'});
    assert.deepEqual([...pending.values()].map(t => t.ms), [8000]);
    runOut();
    assert.equal(offer.task, null);
    assert.equal(expirations(), 1);
    offer.end();
});

test('the latest completion takes the offer over, for its own full time', () => {
    const {offer, pending, runOut, expirations} = setup();
    offer.make({id: 1, title: 'one'});
    offer.make({id: 2, title: 'two'});
    assert.equal(pending.size, 1, 'the first offer\'s timer went with it');
    assert.equal(offer.task.id, 2);
    runOut();
    assert.equal(expirations(), 1);
});

test('an offer that is ended leaves no timer and is not told as run out', () => {
    const {offer, pending, expirations} = setup();
    offer.make({id: 1, title: 'one'});
    offer.end();
    offer.end();
    assert.equal(offer.task, null);
    assert.equal(pending.size, 0);
    assert.equal(expirations(), 0);
});
