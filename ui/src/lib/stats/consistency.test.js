import assert from 'node:assert/strict';
import test from 'node:test';

import { checkBandwidth, findConsistencyIssues, mergeProposals, peakRate } from './consistency.js';

let counter = 0;
function inst(overrides = {}) {
  counter += 1;
  return {
    id: String(overrides.id ?? counter),
    host: 'tracker.example',
    announceKey: 'https://tracker.example/announce',
    client: 'qbittorrent',
    clientVersion: '5.0.0',
    port: 6881,
    vpnPortSync: false,
    active: true,
    uploadRate: 100,
    downloadRate: 200,
    randomizeRates: false,
    randomRangePercent: 20,
    progressiveRatesEnabled: false,
    targetUploadRate: 0,
    targetDownloadRate: 0,
    ...overrides,
  };
}

test('consistent groups produce no issue', () => {
  assert.deepEqual(findConsistencyIssues([inst(), inst(), inst()]), []);
});

test('single torrent groups are ignored', () => {
  assert.deepEqual(findConsistencyIssues([inst({ client: 'deluge' })]), []);
});

test('minority client and port are proposed the majority values', () => {
  const list = [
    inst({ id: 'a' }),
    inst({ id: 'b' }),
    inst({ id: 'c', client: 'transmission', clientVersion: '4.0.0', port: 51413 }),
  ];
  const [group] = findConsistencyIssues(list);
  assert.equal(group.issues.length, 1);
  const [issue] = group.issues;
  assert.equal(issue.instance.id, 'c');
  assert.deepEqual(issue.reasons, ['client', 'port']);
  assert.deepEqual(issue.patch, {
    selectedClient: 'qbittorrent',
    selectedClientVersion: '5.0.0',
    port: 6881,
  });
  assert.equal(group.client.tie, false);
});

test('a different client version counts as a different client', () => {
  const list = [inst(), inst(), inst({ clientVersion: '4.6.0' })];
  const [group] = findConsistencyIssues(list);
  assert.deepEqual(group.issues[0].patch, {
    selectedClient: 'qbittorrent',
    selectedClientVersion: '5.0.0',
  });
});

test('a tie is flagged and broken by active instances', () => {
  const list = [
    inst({ id: 'a', port: 1111, active: false }),
    inst({ id: 'b', port: 2222, active: true }),
  ];
  const [group] = findConsistencyIssues(list);
  assert.equal(group.port.tie, true);
  assert.equal(group.port.value, 2222);
  assert.equal(group.issues[0].instance.id, 'a');
});

test('different announce URLs are checked independently', () => {
  const list = [
    inst({ port: 1 }),
    inst({ port: 1 }),
    inst({ announceKey: 'https://other/announce', host: 'other', port: 2 }),
    inst({ announceKey: 'https://other/announce', host: 'other', port: 2 }),
  ];
  assert.deepEqual(findConsistencyIssues(list), []);
});

test('grouping by host merges announce URLs of the same tracker', () => {
  const list = [
    inst({ announceKey: 'https://tracker.example/a' }),
    inst({ announceKey: 'https://tracker.example/b', port: 9999 }),
    inst({ announceKey: 'https://tracker.example/c' }),
  ];
  assert.equal(findConsistencyIssues(list).length, 0);
  const [group] = findConsistencyIssues(list, { groupBy: 'host' });
  assert.equal(group.issues[0].patch.port, 6881);
});

test('VPN port sync instances neither vote nor get a port patch', () => {
  const list = [
    inst({ id: 'a', port: 6881 }),
    inst({ id: 'b', port: 6881 }),
    inst({ id: 'c', port: 40000, vpnPortSync: true }),
    inst({ id: 'd', port: 40000, vpnPortSync: true }),
    inst({ id: 'e', port: 40000, vpnPortSync: true }),
  ];
  assert.deepEqual(findConsistencyIssues(list), []);
});

test('peakRate takes the random margin and progressive target into account', () => {
  const base = inst({ randomizeRates: true, randomRangePercent: 50 });
  assert.equal(peakRate(base, 'up'), 150);
  assert.equal(peakRate(base, 'up', { includeRandomMargin: false }), 100);
  const progressive = inst({ progressiveRatesEnabled: true, targetUploadRate: 400 });
  assert.equal(peakRate(progressive, 'up'), 400);
});

test('bandwidth: groups under the limit are fine', () => {
  const { groups, total } = checkBandwidth([inst(), inst()], {
    uploadKBps: 1000,
    downloadKBps: 1000,
  });
  assert.equal(groups[0].over, false);
  assert.equal(groups[0].up, 200);
  assert.equal(total.up, 200);
  assert.deepEqual(groups[0].patches, []);
});

test('bandwidth: an excess is shared proportionally and lands on the limit', () => {
  const list = [inst({ id: 'a', uploadRate: 300 }), inst({ id: 'b', uploadRate: 100 })];
  const { groups } = checkBandwidth(list, { uploadKBps: 200, downloadKBps: 10000 });
  const [group] = groups;
  assert.equal(group.overUp, true);
  assert.equal(group.overDown, false);
  assert.equal(group.upFactor, 0.5);
  assert.deepEqual(
    group.patches.map(entry => [entry.instance.id, entry.patch]),
    [
      ['a', { uploadRate: 150 }],
      ['b', { uploadRate: 50 }],
    ]
  );
});

test('bandwidth: stopped instances do not count', () => {
  const list = [inst({ uploadRate: 300 }), inst({ uploadRate: 300, active: false })];
  const { groups } = checkBandwidth(list, { uploadKBps: 400, downloadKBps: 10000 });
  assert.equal(groups[0].up, 300);
  assert.equal(groups[0].over, false);
});

test('bandwidth: progressive targets are scaled too', () => {
  const list = [
    inst({ uploadRate: 100, progressiveRatesEnabled: true, targetUploadRate: 400 }),
    inst({ uploadRate: 100 }),
  ];
  const { groups } = checkBandwidth(list, { uploadKBps: 250, downloadKBps: 10000 });
  const [first] = groups[0].patches;
  assert.equal(first.patch.uploadRate, 50);
  assert.equal(first.patch.targetUploadRate, 200);
});

test('mergeProposals combines the patches of one instance', () => {
  const a = inst({ id: 'a' });
  const merged = mergeProposals([
    { instance: a, patch: { port: 1 } },
    { instance: a, patch: { uploadRate: 5 } },
  ]);
  assert.equal(merged.length, 1);
  assert.deepEqual(merged[0].patch, { port: 1, uploadRate: 5 });
});
