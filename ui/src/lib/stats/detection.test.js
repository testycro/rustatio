import assert from 'node:assert/strict';
import test from 'node:test';

import { DETECTION_TIPS, importanceColor, importanceLabel } from './detectionTips.js';
import {
  applyPatch,
  evaluateDetection,
  isRoundRate,
  proposalsOf,
  proposeAllFixes,
  summarize,
  worstImportance,
} from './detection.js';

let counter = 0;
// A torrent that respects the whole charter.
function clean(overrides = {}) {
  counter += 1;
  return {
    id: String(overrides.id ?? counter),
    name: `t${counter}`,
    host: 'tracker.example',
    announceKey: 'https://tracker.example/announce',
    client: 'qbittorrent',
    clientVersion: '5.0.0',
    port: 6881,
    vpnPortSync: true,
    active: true,
    uploadRate: 47,
    downloadRate: 103,
    randomizeRates: true,
    randomRangePercent: 20,
    progressiveRatesEnabled: true,
    targetUploadRate: 0,
    targetDownloadRate: 0,
    completionPercent: 100,
    stopAtRatioEnabled: true,
    stopAtRatio: 3,
    stopAtUploadedEnabled: false,
    stopAtDownloadedEnabled: false,
    stopAtSeedTimeEnabled: false,
    ...overrides,
  };
}

const ctx = { limits: { uploadKBps: 100_000, downloadKBps: 100_000 }, maxStopRatio: 5 };
const byId = (checks, id) => checks.find(check => check.id === id);

test('the charter has the 8 tips of the settings with a level each', () => {
  assert.equal(DETECTION_TIPS.length, 8);
  for (const tip of DETECTION_TIPS) {
    assert.ok(['critical', 'high', 'medium'].includes(tip.importance), tip.id);
  }
  assert.equal(new Set(DETECTION_TIPS.map(tip => tip.id)).size, 8);
  assert.equal(importanceLabel('high'), 'Important');
  assert.match(importanceColor('critical'), /stat-leecher/);
});

test('a torrent that follows the charter has no finding', () => {
  const checks = evaluateDetection([clean(), clean()], ctx);
  assert.deepEqual(
    checks.filter(check => check.findings.length > 0).map(check => check.id),
    []
  );
  assert.equal(byId(checks, 'vpn').status, 'manual');
  assert.equal(byId(checks, 'rates').status, 'ok');
});

test('static rates are flagged and fixed with a random range', () => {
  const checks = evaluateDetection(
    [clean({ id: 'a', randomizeRates: false, randomRangePercent: 0 })],
    ctx
  );
  const check = byId(checks, 'randomize');
  assert.equal(check.status, 'high');
  assert.deepEqual(proposalsOf(check)[0].patch, { randomizeRates: true, randomRangePercent: 20 });
});

test('progressive rates start at half the rate and reach the configured one', () => {
  const instance = clean({ progressiveRatesEnabled: false, uploadRate: 80, downloadRate: 0 });
  const check = byId(evaluateDetection([instance], ctx), 'progressive');
  assert.equal(check.status, 'medium');
  assert.deepEqual(check.fixable[0].patch, {
    progressiveRatesEnabled: true,
    targetUploadRate: 80,
    uploadRate: 40,
  });
});

test('round rates: only when they are not randomized, patch removes the roundness', () => {
  assert.equal(isRoundRate(100), true);
  assert.equal(isRoundRate(47), false);
  assert.equal(isRoundRate(52.5), false);
  assert.equal(isRoundRate(5), false);

  const randomized = clean({ uploadRate: 50, downloadRate: 100 });
  assert.equal(byId(evaluateDetection([randomized], ctx), 'round').findings.length, 0);

  const fixed = clean({
    id: 'x',
    randomizeRates: true,
    randomRangePercent: 2,
    uploadRate: 50,
    downloadRate: 100,
  });
  const check = byId(evaluateDetection([fixed], ctx), 'round');
  assert.equal(check.findings.length, 1);
  const { patch } = check.fixable[0];
  assert.ok(patch.uploadRate < 50 && patch.uploadRate >= 46 && !isRoundRate(patch.uploadRate));
  assert.ok(patch.downloadRate < 100 && !isRoundRate(patch.downloadRate));
  // always the same result for the same torrent
  assert.deepEqual(byId(evaluateDetection([fixed], ctx), 'round').fixable[0].patch, patch);
});

test('a torrent stuck below 100% that never downloads is flagged and completed', () => {
  const stuck = clean({ completionPercent: 0, downloadRate: 0 });
  const check = byId(
    evaluateDetection([stuck, clean({ completionPercent: 0 })], ctx),
    'completion'
  );
  assert.equal(check.findings.length, 1);
  assert.deepEqual(check.fixable[0].patch, { completionPercent: 100 });
});

test('stop conditions: missing or far too high are flagged', () => {
  const none = clean({ id: 'n', stopAtRatioEnabled: false });
  const high = clean({ id: 'h', stopAtRatio: 20 });
  const seedTime = clean({ id: 's', stopAtRatioEnabled: false, stopAtSeedTimeEnabled: true });
  const check = byId(evaluateDetection([none, high, seedTime], ctx), 'overdo');
  assert.deepEqual(check.findings.map(entry => entry.instance.id).sort(), ['h', 'n']);
  assert.deepEqual(check.fixable.find(e => e.instance.id === 'n').patch, {
    stopAtRatioEnabled: true,
    stopAtRatio: 5,
  });
  assert.deepEqual(check.fixable.find(e => e.instance.id === 'h').patch, { stopAtRatio: 5 });
});

test('client and port consistency and bandwidth are part of the charter', () => {
  const list = [
    clean({ id: 'a' }),
    clean({ id: 'b' }),
    clean({ id: 'c', client: 'deluge', port: 51413 }),
  ];
  const history = byId(evaluateDetection(list, ctx), 'history');
  assert.equal(history.status, 'high');
  assert.equal(history.fixable[0].patch.selectedClient, 'qbittorrent');

  const heavy = [
    clean({ uploadRate: 90_000, randomizeRates: false }),
    clean({ uploadRate: 90_000, randomizeRates: false }),
  ];
  const rates = byId(evaluateDetection(heavy, ctx), 'rates');
  assert.equal(rates.status, 'high');
  assert.equal(rates.fixable.length, 2);
});

test('the vpn tip cannot be verified and has nothing to fix', () => {
  const check = byId(evaluateDetection([clean({ vpnPortSync: false })], ctx), 'vpn');
  assert.equal(check.status, 'manual');
  assert.equal(check.fixable.length, 0);
  assert.match(check.detail, /Cannot be checked/);
});

test('fixing everything gives a clean result (second pass finds nothing to fix)', () => {
  const messy = [
    clean({
      id: 'a',
      randomizeRates: false,
      randomRangePercent: 0,
      progressiveRatesEnabled: false,
      uploadRate: 50,
      downloadRate: 100,
      stopAtRatioEnabled: false,
    }),
    clean({ id: 'b', client: 'deluge', port: 51413, completionPercent: 0, downloadRate: 0 }),
    clean({ id: 'c' }),
    clean({
      id: 'd',
      randomizeRates: false,
      uploadRate: 70_000,
      downloadRate: 200,
      progressiveRatesEnabled: false,
    }),
  ];
  const proposals = proposeAllFixes(messy, ctx);
  assert.ok(proposals.length >= 3);

  const patches = new Map(proposals.map(({ instance, patch }) => [instance.id, patch]));
  const after = messy.map(instance => applyPatch(instance, patches.get(instance.id) ?? {}));
  const remaining = evaluateDetection(after, ctx).filter(check => check.fixable.length > 0);
  assert.deepEqual(
    remaining.map(check => check.id),
    []
  );
});

test('applyPatch maps the client keys onto the model', () => {
  const next = applyPatch(clean(), { selectedClient: 'deluge', selectedClientVersion: '2.0' });
  assert.equal(next.client, 'deluge');
  assert.equal(next.clientVersion, '2.0');
});

test('summary and worst level per torrent', () => {
  const list = [
    clean({ id: 'a', randomizeRates: false, progressiveRatesEnabled: false }),
    clean({ id: 'b' }),
  ];
  const checks = evaluateDetection(list, ctx);
  const summary = summarize(checks);
  assert.equal(summary.byLevel.high, 1);
  assert.equal(summary.byLevel.medium, 1);
  assert.equal(summary.torrents, 1);
  assert.equal(summary.fixable, 1);
  assert.equal(worstImportance(checks, 'a'), 'high');
  assert.equal(worstImportance(checks, 'b'), null);
});

test('describePatch lists what changes', async () => {
  const { describePatch } = await import('./detection.js');
  const lines = describePatch(clean({ randomizeRates: false, uploadRate: 50 }), {
    randomizeRates: true,
    uploadRate: 46,
  });
  assert.deepEqual(lines.sort(), ['randomization off → on', 'upload 50 → 46']);
});
