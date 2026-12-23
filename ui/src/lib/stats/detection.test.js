import assert from 'node:assert/strict';
import test from 'node:test';

import { DETECTION_TIPS, importanceColor, importanceLabel } from './detectionTips.js';
import {
  applyPatch,
  evaluateDetection,
  isRoundRate,
  proposalsOf,
  proposeAllFixes,
  stoppingOf,
  summarize,
  worstImportances,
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
    ratio: 1,
    randomizeRatio: false,
    randomRatioRangePercent: 10,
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

test('progressive rates climb to the configured rate, which is left unchanged', () => {
  const instance = clean({ progressiveRatesEnabled: false, uploadRate: 80, downloadRate: 0 });
  const check = byId(evaluateDetection([instance], ctx), 'progressive');
  assert.equal(check.status, 'medium');
  assert.deepEqual(check.fixable[0].patch, {
    progressiveRatesEnabled: true,
    targetUploadRate: 80,
    targetDownloadRate: 0,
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
  assert.equal(worstImportances(checks).get('a'), 'high');
  assert.equal(worstImportances(checks).get('b'), undefined);
});

test('describePatch lists what changes', async () => {
  const { describePatch } = await import('./detection.js');
  const lines = describePatch(clean({ randomizeRates: false, uploadRate: 50 }), {
    randomizeRates: true,
    uploadRate: 46,
  });
  assert.deepEqual(lines.sort(), ['randomization off → on', 'upload 50 → 46']);
});

test('progressive rates also cover the torrents at 0 KB/s', () => {
  const instance = clean({ progressiveRatesEnabled: false, uploadRate: 0, downloadRate: 0 });
  const [proposal] = proposalsOf(byId(evaluateDetection([instance], ctx), 'progressive'));
  assert.equal(proposal.patch.targetUploadRate, 0);
  assert.equal(proposal.patch.targetDownloadRate, 0);
});

test('shifting round rates keeps a rate equal to its target', () => {
  const instance = clean({
    randomizeRates: false,
    uploadRate: 50,
    targetUploadRate: 50,
    progressiveRatesEnabled: true,
  });
  const [proposal] = proposalsOf(byId(evaluateDetection([instance], ctx), 'round'));
  assert.equal(proposal.patch.uploadRate, proposal.patch.targetUploadRate);
});

test('a random range too small to matter counts as static rates', () => {
  const instance = clean({ randomizeRates: true, randomRangePercent: 0 });
  const [proposal] = proposalsOf(byId(evaluateDetection([instance], ctx), 'randomize'));
  assert.equal(proposal.patch.randomRangePercent, 20);
});

test('a target left above a rate set to 0 is reported and cleared', () => {
  const instance = clean({
    progressiveRatesEnabled: true,
    uploadRate: 0,
    targetUploadRate: 50,
    downloadRate: 100,
    targetDownloadRate: 100,
  });
  const [proposal] = proposalsOf(byId(evaluateDetection([instance], ctx), 'progressive'));
  assert.deepEqual(proposal.patch, { targetUploadRate: 0 });
});

test('completion looks at the rate reached, not only the starting one', () => {
  const instance = clean({
    completionPercent: 50,
    progressiveRatesEnabled: true,
    downloadRate: 0,
    targetDownloadRate: 80,
  });
  assert.equal(byId(evaluateDetection([instance], ctx), 'completion').findings.length, 0);
});

test('a torrent already past the stop ratio is listed apart', () => {
  const past = clean({ id: 'past', stopAtRatioEnabled: false, ratio: 7.2 });
  // Drawn between 4.5 and 5.5: 4.6 could already be past it
  const near = clean({ id: 'near', stopAtRatio: 9, randomizeRatio: true, ratio: 4.6 });
  const below = clean({ id: 'below', stopAtRatio: 9, ratio: 4.6 });
  const check = byId(evaluateDetection([past, near, below], ctx), 'overdo');
  assert.equal(check.findings.length, 3);
  assert.deepEqual(
    check.fixable.map(({ instance }) => instance.id),
    ['below']
  );
  assert.deepEqual(
    stoppingOf([check]).map(({ instance, patch }) => [instance.id, patch]),
    [
      ['past', { stopAtRatioEnabled: true, stopAtRatio: 5 }],
      ['near', { stopAtRatio: 5 }],
    ]
  );
  const all = proposeAllFixes([past, near, below], ctx);
  assert.deepEqual(
    all.filter(({ patch }) => 'stopAtRatio' in patch).map(({ instance }) => instance.id),
    ['below']
  );
});

test('a download limit does not stop a complete torrent', () => {
  const only = { stopAtRatioEnabled: false, stopAtDownloadedEnabled: true };
  const count = overrides =>
    byId(evaluateDetection([clean({ ...only, ...overrides })], ctx), 'overdo').findings.length;
  assert.equal(count({ completionPercent: 100 }), 1);
  assert.equal(count({ completionPercent: 40 }), 0);
});

test('the download rate of complete torrents uses no bandwidth', () => {
  const limits = { uploadKBps: 100_000, downloadKBps: 150 };
  const rates = instances =>
    byId(evaluateDetection(instances, { ...ctx, limits }), 'rates').fixable.length;
  assert.equal(rates([clean(), clean(), clean()]), 0);
  assert.equal(
    rates([clean(), clean({ completionPercent: 10 }), clean({ completionPercent: 10 })]),
    2
  );
});

// Whatever the settings: once everything is fixed, nothing is left to fix (a button that comes
// back forever), no limit is exceeded and no torrent is ended by the fix.
test('fixing everything converges for any mix of torrents', () => {
  let seed = 1;
  const random = () => (seed = (seed * 48271) % 2147483647) / 2147483647;
  const pick = values => values[Math.floor(random() * values.length)];
  const rate = () => pick([0, 0, 1.1, 10, 25, 50, 47.3, 100, 5000]);
  for (let round = 0; round < 400; round += 1) {
    const instances = Array.from({ length: 1 + Math.floor(random() * 12) }, (_, index) =>
      clean({
        id: `${round}-${index}`,
        announceKey: pick(['a', 'b']),
        client: pick(['qbittorrent', 'utorrent']),
        clientVersion: pick(['', '5.0.0', '5.1.0']),
        port: pick([0, 6881, 7000]),
        vpnPortSync: random() < 0.2,
        active: random() < 0.8,
        uploadRate: rate(),
        downloadRate: rate(),
        targetUploadRate: rate(),
        targetDownloadRate: rate(),
        randomizeRates: random() < 0.5,
        randomRangePercent: pick([0, 3, 20, 50]),
        progressiveRatesEnabled: random() < 0.5,
        completionPercent: pick([0, 40, 100]),
        ratio: pick([0, 2, 4.8, 7]),
        randomizeRatio: random() < 0.3,
        stopAtRatioEnabled: random() < 0.5,
        stopAtRatio: pick([2, 5, 9]),
        stopAtUploadedEnabled: random() < 0.2,
        stopAtDownloadedEnabled: random() < 0.3,
        stopAtSeedTimeEnabled: random() < 0.2,
      })
    );
    const context = {
      ...ctx,
      includeRandomMargin: random() < 0.5,
      limits: { uploadKBps: pick([80, 2000]), downloadKBps: pick([80, 2000]) },
    };
    const patches = new Map(
      proposeAllFixes(instances, context).map(({ instance, patch }) => [instance.id, patch])
    );
    const fixed = instances.map(instance => applyPatch(instance, patches.get(instance.id) ?? {}));
    const left = evaluateDetection(fixed, context).filter(check => check.fixable.length > 0);
    assert.deepEqual(
      left.map(check => [check.id, check.fixable[0].message, check.fixable[0].patch]),
      [],
      `round ${round}`
    );
    for (const instance of fixed) {
      if (patches.get(instance.id)?.stopAtRatio) assert.ok(instance.ratio < instance.stopAtRatio);
    }
  }
});

test('a seed time or an upload limit does not replace the ratio limit', () => {
  const check = byId(
    evaluateDetection(
      [
        clean({ id: 'time', stopAtRatio: 2, stopAtSeedTimeEnabled: true, ratio: 0.8 }),
        clean({ id: 'size', stopAtRatio: 2, stopAtUploadedEnabled: true, ratio: 0.8 }),
      ],
      { ...ctx, maxStopRatio: 1.5 }
    ),
    'overdo'
  );
  assert.deepEqual(
    check.fixable.map(({ instance, patch }) => [instance.id, patch]),
    [
      ['time', { stopAtRatio: 1.5 }],
      ['size', { stopAtRatio: 1.5 }],
    ]
  );
});
