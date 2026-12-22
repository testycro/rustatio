import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createBatcher } from './batcher.js';

const tick = async () => {
  for (let i = 0; i < 5; i++) await Promise.resolve();
};

test('a burst is handled in one call', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const calls = [];
  const batcher = createBatcher(async batch => calls.push(batch), 100);
  for (let i = 0; i < 300; i++) batcher.add(i);
  t.mock.timers.tick(99);
  assert.equal(calls.length, 0);
  t.mock.timers.tick(1);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].length, 300);
});

test('values that arrive during a call wait for the next one', async t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const calls = [];
  let finish;
  const batcher = createBatcher(batch => {
    calls.push(batch);
    return new Promise(resolve => (finish = resolve));
  }, 100);
  batcher.add('a');
  t.mock.timers.tick(100);
  batcher.add('b');
  t.mock.timers.tick(1000);
  assert.deepEqual(calls, [['a']]);
  finish();
  await tick();
  t.mock.timers.tick(100);
  assert.deepEqual(calls, [['a'], ['b']]);
});

test('nothing runs once stopped', t => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const calls = [];
  const batcher = createBatcher(async batch => calls.push(batch), 100);
  batcher.add(1);
  batcher.stop();
  batcher.add(2);
  t.mock.timers.tick(1000);
  assert.deepEqual(calls, []);
});
