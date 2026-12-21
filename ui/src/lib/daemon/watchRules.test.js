import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  WATCH_DEFAULTS,
  createWatchRule,
  parseWatchRules,
  serializeWatchRule,
  serializeWatchRules,
} from './watchRules.js';

test('a rule round-trips', () => {
  const line =
    'log.message ~ "unregistered torrent" AND log.level = ERROR | stop | Dead {time} | strikes=1 window=10min duration=0 announce=60 announce_on="sending announce"/announcing reset_on=""';
  const [rule] = parseWatchRules(line);
  assert.equal(rule.action, 'stop');
  assert.equal(rule.tags, 'Dead {time}');
  assert.equal(rule.strikes, '1');
  assert.equal(rule.window, '10min');
  assert.equal(rule.duration, '0');
  assert.equal(rule.announce, '60');
  assert.equal(rule.announce_on, 'sending announce/announcing');
  assert.equal(rule.reset_on, '');
  assert.equal(rule.conditions[0].val, 'unregistered torrent');
  assert.equal(serializeWatchRule(rule), line);
});

test('missing options are written with the built-in values', () => {
  const rules = parseWatchRules('# comment\nlog.level = WARN | pause |\n');
  assert.equal(rules.length, 1);
  assert.equal(rules[0].strikes, WATCH_DEFAULTS.strikes);
  assert.equal(
    serializeWatchRules(rules),
    'log.level = WARN | pause |  | strikes=3 window=1h duration=1h announce=130 announce_on=announcing reset_on=complete/successfully\n'
  );
});

test('a condition the list cannot show is kept as written', () => {
  const [rule] = parseWatchRules('(log.level = WARN OR log.level = ERROR) | pause | | strikes=2');
  assert.equal(rule.raw, '(log.level = WARN OR log.level = ERROR)');
  assert.equal(
    serializeWatchRule(rule),
    '(log.level = WARN OR log.level = ERROR) | pause |  | strikes=2 window=1h duration=1h announce=130 announce_on=announcing reset_on=complete/successfully'
  );
});

test('a new rule has its own settings; values with spaces are quoted', () => {
  const rule = createWatchRule();
  rule.conditions[1].val = 'tracker is down';
  rule.window = '30min';
  assert.equal(
    serializeWatchRule(rule),
    'log.level ~ WARN AND log.message ~ "tracker is down" | pause |  | strikes=3 window=30min duration=1h announce=130 announce_on=announcing reset_on=complete/successfully'
  );
});
