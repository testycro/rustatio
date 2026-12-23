import assert from 'node:assert/strict';
import fs from 'node:fs';
import test from 'node:test';

import {
  describeExample,
  describeFinding,
  describePath,
  describePreview,
  describeThresholds,
} from './ruleCheck.js';

test('every problem the daemon can report has a text', () => {
  const file = new URL('../../../../rustatio-daemon/src/rule_check.rs', import.meta.url);
  const source = fs.readFileSync(file, 'utf8');
  const codes = [
    ...source.matchAll(/(?:Finding::new|report)\(\s*"([a-z_]+)"/g),
    ...source.matchAll(/\("([a-z_]+)", Severity::/g),
  ].map(match => match[1]);
  assert.ok(new Set(codes).size >= 22, String(new Set(codes).size));
  for (const code of codes) {
    const { title, help } = describeFinding({ code, rules: [1, 2], values: {} });
    assert.ok(title !== code && help, code);
  }
  assert.equal(describeFinding({ code: 'newer', rules: [], values: {} }).title, 'newer');
});

test('the example is written like the rules', () => {
  assert.deepEqual(
    describeExample([
      ['stats.ratio', 2.5],
      ['stats.idling_reason', null],
      ['tags', ['F', 'P']],
      ['torrent.info_hash = ab', false],
    ]),
    ['stats.ratio = 2.5', 'stats.idling_reason = null', 'tags = F, P', 'torrent.info_hash != ab']
  );
  assert.deepEqual(describeExample([['tags', []]]), ['no tag']);
});

test('the preview puts the deletions first', () => {
  const preview = {
    torrents: 3,
    tags: { count: 3, names: ['a', 'b', 'c'] },
    delete: { count: 1, names: ['a'] },
  };
  assert.deepEqual(
    describePreview(preview).map(({ action, text }) => [action, text]),
    [
      ['delete', 'delete 1 torrent(s)'],
      ['tags', 'change the tags of 3 torrent(s)'],
    ]
  );
  assert.deepEqual(describePreview(undefined), []);
});

test('the way to a conflict is told cycle by cycle', () => {
  const path = [{ example: [['stats.ratio', 3]], steps: [6, 7], tags: ['F', 'SR'] }];
  assert.deepEqual(describePath({ path }), [
    { seen: ['stats.ratio = 3'], rules: '6, 7', tags: 'F, SR' },
  ]);
  // A daemon that does not send it yet
  assert.deepEqual(describePath({}), []);
});

test('the thresholds drawn by the daemon are shown', () => {
  const range = { path: 'stats.ratio', low: 1.4, high: 2.4, rules: [6] };
  assert.deepEqual(
    describeThresholds([
      { ...range, value: 2.1234 },
      { ...range, value: null },
    ]),
    [
      { range: 'stats.ratio: 1.4 - 2.4', rules: '6', value: '2.13' },
      { range: 'stats.ratio: 1.4 - 2.4', rules: '6', value: '' },
    ]
  );
  assert.deepEqual(describeThresholds(undefined), []);
});
