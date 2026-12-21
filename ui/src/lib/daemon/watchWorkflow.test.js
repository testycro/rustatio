import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { graphToRules, rulesToGraph } from './workflow.js';
import { WATCH_DIALECT, parseDuration, watchActionIssue, watchSummary } from './watchWorkflow.js';

const DEFAULT_FILE = new URL(
  '../../../../rustatio-daemon/src/default_watcher_rules.txt',
  import.meta.url
);
const FORMER =
  'log.level ~ WARN AND log.announcing = true | pause | Err {time} | strikes=3 window=1h duration=1h announce=130 announce_on=announcing reset_on=complete/successfully';

function roundTrip(text) {
  const graph = rulesToGraph(text, WATCH_DIALECT);
  return graphToRules(graph.nodes, graph.edges, WATCH_DIALECT);
}

test('the default watcher rules survive the workflow round trip', () => {
  const out = roundTrip(readFileSync(DEFAULT_FILE, 'utf8'));
  assert.deepEqual(out.issues, []);
  assert.equal(out.text.trim(), FORMER);
});

test('the options of each rule are kept, and rules sharing a start stay separate', () => {
  const text = [
    'log.message ~ "no route" | stop | | strikes=2 window=30m duration=0 announce=60 announce_on="a b"/c reset_on=""',
    'log.message ~ timeout | addtags | T {time} | strikes=5 window=2h duration=1h30 announce=130 announce_on=announcing reset_on=complete',
  ].join('\n');
  const out = roundTrip(text);
  assert.deepEqual(out.issues, []);
  assert.deepEqual(out.text.trim().split('\n'), text.split('\n'));
  assert.deepEqual(out.order && Object.values(out.order).sort(), [1, 2]);
});

test('missing options get the built-in values when saved', () => {
  const out = roundTrip('log.message ~ x | pause | |');
  assert.match(out.text, /strikes=3 window=1h duration=1h announce=130/);
});

test('values with spaces are quoted so the daemon parser reads them', () => {
  const graph = rulesToGraph(FORMER, WATCH_DIALECT);
  const cond = graph.nodes.find(n => n.data.kind === 'and');
  cond.data.items[0] = { field: 'log.message', op: '~', val: 'connection refused' };
  const out = graphToRules(graph.nodes, graph.edges, WATCH_DIALECT);
  assert.match(out.text, /^log\.message ~ "connection refused" AND log\.announcing = true \|/);
});

test('invalid action blocks are reported and not written', () => {
  const bad = [
    'log.message ~ x | addtags | | strikes=3',
    'log.message ~ x | pause | | strikes=0',
    'log.message ~ x | pause | | window=0',
    'log.message ~ x | pause | | duration=abc',
    'log.message ~ x | delete | |',
  ];
  for (const line of bad) {
    const out = roundTrip(line);
    assert.equal(out.issues.length, 1, line);
    assert.equal(out.text.trim(), '', line);
  }
});

test('durations are read like the daemon does', () => {
  assert.equal(parseDuration('3600'), 3600);
  assert.equal(parseDuration('90s'), 90);
  assert.equal(parseDuration('30min'), 1800);
  assert.equal(parseDuration('30m'), 1800);
  assert.equal(parseDuration('2h'), 7200);
  assert.equal(parseDuration('1h30'), 5400);
  assert.equal(parseDuration('1d'), 86400);
  assert.equal(parseDuration('0'), 0);
  assert.equal(parseDuration('abc'), null);
  assert.equal(parseDuration(''), null);
  assert.equal(watchActionIssue({ action: 'pause', duration: '0' }), '');
});

test('the block summary shows strikes, window and duration', () => {
  assert.equal(
    watchSummary({ tags: 'X', strikes: '3', window: '1h', duration: '0' }),
    'X · ×3 / 1h → ∞'
  );
  assert.equal(watchSummary({}), '×3 / 1h → 1h');
});
