import assert from 'node:assert/strict';
import { test } from 'node:test';
import { quickClicks } from './quickClicks.js';

test('quickClicks only counts clicks that follow each other quickly', () => {
  let time = 0;
  let calls = 0;
  const click = quickClicks(
    10,
    () => calls++,
    500,
    () => time
  );
  const clickTimes = (count, gap) => {
    for (let i = 0; i < count; i++) {
      time += gap;
      click();
    }
  };
  clickTimes(9, 100);
  assert.equal(calls, 0);
  clickTimes(1, 600); // too late: starts again
  clickTimes(8, 100);
  assert.equal(calls, 0);
  clickTimes(1, 100);
  assert.equal(calls, 1);
  clickTimes(10, 600);
  assert.equal(calls, 1);
});
