import { test } from 'node:test';
import assert from 'node:assert/strict';
import { coalesceSummaries } from './summaryCoalescer.js';

const summaries = (...instances) => ({ type: 'summaries', instances });

function setup(t) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const events = [];
  return { events, live: coalesceSummaries(event => events.push(event), 100) };
}

test('a single event is delivered at once', t => {
  const { events, live } = setup(t);
  live.push(summaries({ id: 1, state: 'running' }));
  assert.deepEqual(events, [summaries({ id: 1, state: 'running' })]);
  t.mock.timers.tick(500);
  assert.equal(events.length, 1);
  live.push(summaries({ id: 1, state: 'paused' }));
  assert.equal(events.length, 2);
});

test('a burst becomes two events, with the latest summary of each instance', t => {
  const { events, live } = setup(t);
  for (let id = 0; id < 300; id++) live.push(summaries({ id, state: 'starting' }));
  live.push(summaries({ id: 7, state: 'running' }));
  t.mock.timers.tick(100);
  assert.equal(events.length, 2);
  assert.equal(events[1].instances.length, 299);
  assert.equal(events[1].instances.find(i => i.id === 7).state, 'running');
});

test('other events are not delayed and keep their order', t => {
  const { events, live } = setup(t);
  live.push(summaries({ id: 1 }));
  live.push(summaries({ id: 2 }));
  live.push({ type: 'deleted', id: 2 });
  assert.deepEqual(events.slice(1), [summaries({ id: 2 }), { type: 'deleted', id: 2 }]);
});

test('nothing is delivered once stopped', t => {
  const { events, live } = setup(t);
  live.push(summaries({ id: 1 }));
  live.push(summaries({ id: 2 }));
  live.stop();
  t.mock.timers.tick(500);
  assert.equal(events.length, 1);
});
