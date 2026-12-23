import assert from 'node:assert/strict';
import test from 'node:test';

import {
  createEntry,
  loadHistory,
  planUndo,
  recordChange,
  saveHistory,
  stillUndoable,
} from './fixHistory.js';

const HOUR = 3600 * 1000;
const instance = { id: 'a', name: 'A' };
const configs = config => new Map([['a', config]]);

function fakeStorage(limit = Infinity) {
  const data = {};
  return {
    getItem: key => data[key] ?? null,
    setItem: (key, value) => {
      if (value.length > limit) throw new Error('QuotaExceededError');
      data[key] = value;
    },
  };
}

test('undoing gives back the values replaced by the fix', () => {
  const change = recordChange(
    instance,
    { upload_rate: 50, progressive_rates: false, target_upload_rate: null },
    { progressive_rates: true, target_upload_rate: 50 }
  );
  const plan = planUndo(
    createEntry('x', [change]),
    configs({ upload_rate: 50, progressive_rates: true, target_upload_rate: 50 })
  );
  assert.deepEqual(plan, {
    restores: [
      { id: 'a', name: 'A', config: { progressive_rates: false, target_upload_rate: null } },
    ],
    gone: 0,
    kept: 0,
  });
});

test('a setting changed again since the fix is left alone', () => {
  const change = recordChange(instance, { upload_rate: 50, port: 1 }, { upload_rate: 47, port: 2 });
  const plan = planUndo(createEntry('x', [change]), configs({ upload_rate: 0, port: 2 }));
  assert.deepEqual(plan.restores, [{ id: 'a', name: 'A', config: { port: 1 } }]);
  assert.equal(plan.kept, 1);
});

test('a deleted torrent is counted, not restored', () => {
  const change = recordChange(instance, { port: 1 }, { port: 2 });
  assert.deepEqual(planUndo(createEntry('x', [change]), new Map()), {
    restores: [],
    gone: 1,
    kept: 0,
  });
});

test('the stop ratio comes back with the ratio drawn from it', () => {
  const before = { stop_at_ratio: 9, effective_stop_at_ratio: 9.4 };
  const change = recordChange(instance, before, { stop_at_ratio: 2 });
  const entry = createEntry('x', [change]);
  const fixed = { stop_at_ratio: 2, effective_stop_at_ratio: null };
  assert.deepEqual(planUndo(entry, configs(fixed)).restores[0].config, before);
  // Stop ratio changed by hand since: neither is touched
  const plan = planUndo(entry, configs({ stop_at_ratio: 5, effective_stop_at_ratio: null }));
  assert.deepEqual([plan.restores, plan.kept], [[], 1]);
});

test('the fixes are kept 24 hours', () => {
  const now = Date.now();
  const at = hours => createEntry('x', [{ id: 'a' }], now - hours * HOUR);
  assert.equal(stillUndoable([at(1), at(23.9), at(24.1)], now).length, 2);
  assert.deepEqual(stillUndoable('broken', now), []);
});

test('the oldest fixes make room when the browser is full', () => {
  const entry = label => createEntry(label, [{ id: 'a', name: 'n'.repeat(200) }]);
  const storage = fakeStorage(700);
  const kept = saveHistory([entry('new'), entry('mid'), entry('old')], storage);
  assert.deepEqual(
    kept.map(item => item.label),
    ['new', 'mid']
  );
  assert.deepEqual(loadHistory(storage), kept);
  assert.deepEqual(saveHistory([entry('x')], fakeStorage(10)), []);
});
