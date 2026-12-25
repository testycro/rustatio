import assert from 'node:assert/strict';
import test from 'node:test';

import {
  buildStatsInstances,
  computeOverview,
  fromServerInstance,
  normalizeAnnounceUrl,
  patchToConfig,
} from './statsModel.js';
import { formatLongDuration } from '../core/format.js';
import {
  DEFAULT_STATS_SETTINGS,
  kbpsToMbps,
  mbpsToKBps,
  normalizeStatsSettings,
  readStatsSettings,
  serializeStatsSettings,
  settingsToLimits,
} from './statsSettings.js';

function serverInstance(id, overrides = {}) {
  return {
    id,
    tags: ['a'],
    source: 'manual',
    torrent: {
      name: `torrent ${id}`,
      announce: 'https://Tracker.Example:443/announce?passkey=secret',
      total_size: 1000,
    },
    config: {
      client_type: 'qbittorrent',
      client_version: '5.0.0',
      port: 6881,
      upload_rate: 100,
      download_rate: 200,
    },
    stats: {
      state: 'Running',
      uploaded: 2000,
      downloaded: 500,
      torrent_completion: 100,
      current_upload_rate: 90,
      current_download_rate: 10,
    },
    ...overrides,
  };
}

test('normalizeAnnounceUrl drops the passkey query and normalizes the host', () => {
  assert.equal(
    normalizeAnnounceUrl('https://Tracker.Example/announce?passkey=1'),
    'https://tracker.example/announce'
  );
  assert.equal(
    normalizeAnnounceUrl('https://tracker.example/announce/?x=1'),
    'https://tracker.example/announce'
  );
  assert.equal(normalizeAnnounceUrl('udp://T.org:80/announce'), 'udp://t.org:80/announce');
  assert.equal(normalizeAnnounceUrl('udp://t.org:80/announce'), 'udp://t.org:80/announce');
  assert.equal(normalizeAnnounceUrl(''), '');
});

test('the ratio counts what the torrent has', () => {
  const half = serverInstance('1');
  half.stats.torrent_completion = 50;
  assert.equal(fromServerInstance(half).ratio, 4);
  const overview = computeOverview([
    fromServerInstance(half),
    fromServerInstance(serverInstance('2')),
  ]);
  assert.equal(overview.totals.ratio, 4000 / 1500);
});

test('fromServerInstance builds the model', () => {
  const model = fromServerInstance(serverInstance('1'));
  assert.equal(model.state, 'running');
  assert.equal(model.active, true);
  assert.equal(model.client, 'qbittorrent');
  assert.equal(model.host, 'tracker.example');
  assert.equal(model.ratio, 2);
  assert.equal(model.announceKey, 'https://tracker.example/announce');
});

test('an idling running instance is idle', () => {
  const inst = serverInstance('1');
  inst.stats.is_idling = true;
  assert.equal(fromServerInstance(inst).state, 'idle');
});

test('buildStatsInstances prefers the backend and completes with the store', () => {
  const list = buildStatsInstances(
    [serverInstance('1')],
    [
      { id: '1', torrent: { announce: 'x' } },
      { id: '2', torrent: { name: 'two', announce: 'https://t/a' }, selectedClient: 'deluge' },
      { id: '3', torrent: null },
    ]
  );
  assert.deepEqual(
    list.map(item => item.id),
    ['1', '2']
  );
  assert.equal(list[1].client, 'deluge');
  assert.equal(list[1].state, 'stopped');
});

test('computeOverview aggregates', () => {
  const stopped = serverInstance('2');
  stopped.stats.state = 'Stopped';
  const overview = computeOverview([
    fromServerInstance(serverInstance('1')),
    fromServerInstance(stopped),
  ]);
  assert.equal(overview.totals.count, 2);
  assert.equal(overview.totals.active, 1);
  assert.equal(overview.totals.uploaded, 4000);
  assert.equal(overview.totals.currentUp, 90);
  assert.equal(overview.totals.ratio, 2);
  assert.deepEqual(overview.states, { running: 1, stopped: 1 });
  assert.equal(overview.trackers[0].count, 2);
  assert.equal(overview.trackers[0].host, 'tracker.example');
  assert.equal(overview.clients[0].count, 2);
  assert.equal(overview.topUploaded.length, 2);
});

test('1 Gbps is about 122 070 KB/s and back', () => {
  assert.equal(Math.round(mbpsToKBps(1000)), 122070);
  assert.equal(Math.round(kbpsToMbps(mbpsToKBps(250))), 250);
});

test('settings normalization falls back to 1 Gbps', () => {
  assert.deepEqual(normalizeStatsSettings(null), DEFAULT_STATS_SETTINGS);
  assert.deepEqual(normalizeStatsSettings('{bad'), DEFAULT_STATS_SETTINGS);
  const custom = normalizeStatsSettings({
    uploadMbps: '250',
    downloadMbps: -3,
    groupBy: 'host',
    includeRandomMargin: false,
    maxStopRatio: '3',
  });
  assert.equal(custom.uploadMbps, 250);
  assert.equal(custom.maxStopRatio, 3);
  assert.equal(normalizeStatsSettings({ maxStopRatio: 0 }).maxStopRatio, 2);
  assert.equal(custom.downloadMbps, 1000);
  assert.equal(custom.groupBy, 'host');
  assert.equal(custom.includeRandomMargin, false);
  assert.ok(settingsToLimits(custom).uploadKBps < settingsToLimits(null).uploadKBps);
});

test('the completion is the current one, not the one the session started from', () => {
  const server = serverInstance('1');
  server.config.completion_percent = 40;
  server.stats.torrent_completion = 100;
  assert.equal(fromServerInstance(server).completionPercent, 100);
});

test('patchToConfig only sends what a fix changes', () => {
  assert.deepEqual(patchToConfig({ targetUploadRate: 0, progressiveRatesEnabled: true }), {
    target_upload_rate: 0,
    progressive_rates: true,
  });
  assert.deepEqual(patchToConfig({ stopAtRatioEnabled: true, stopAtRatio: 5 }), {
    stop_at_ratio: 5,
  });
  assert.deepEqual(patchToConfig({ selectedClient: 'utorrent', selectedClientVersion: '' }), {
    client_type: 'utorrent',
    client_version: null,
  });
});

test('a saved stop ratio of 5 is only kept when it was chosen', () => {
  assert.equal(readStatsSettings('{"maxStopRatio":5}').maxStopRatio, 2);
  assert.equal(readStatsSettings('{"maxStopRatio":3}').maxStopRatio, 3);
  assert.equal(readStatsSettings(null).maxStopRatio, 2);
  assert.equal(readStatsSettings(serializeStatsSettings({ maxStopRatio: 5 })).maxStopRatio, 5);
});

test('the duration is read from the backend and written in two units', () => {
  const server = serverInstance('1');
  server.stats.elapsed_time = { secs: 273_900, nanos: 5 };
  assert.equal(fromServerInstance(server).seconds, 273_900);
  assert.equal(formatLongDuration(273_900), '3 d 4 h');
  assert.equal(formatLongDuration(3_720), '1 h 2 min');
  assert.equal(formatLongDuration(undefined), '0 min');
});
