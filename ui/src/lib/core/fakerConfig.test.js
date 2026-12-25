import assert from 'node:assert/strict';
import test from 'node:test';

import { mapServerInstance } from '../grid/serverInstanceMapper.js';
import { buildFakerConfig, bytesToGb } from './fakerConfig.js';

test('decimal limits are sent as whole bytes and seconds', () => {
  for (let tenth = 1; tenth < 1000; tenth += 1) {
    const value = tenth / 10;
    const config = buildFakerConfig({
      stopAtUploadedEnabled: true,
      stopAtUploadedGB: value,
      stopAtDownloadedEnabled: true,
      stopAtDownloadedGB: String(value),
      stopAtSeedTimeEnabled: true,
      stopAtSeedTimeHours: value,
      progressiveDurationHours: value,
    });
    assert.ok(Number.isInteger(config.stop_at_uploaded), `${value} GB`);
    assert.ok(Number.isInteger(config.stop_at_downloaded), `${value} GB`);
    assert.ok(Number.isInteger(config.stop_at_seed_time), `${value} h`);
    assert.ok(Number.isInteger(config.progressive_duration), `${value} h`);
    // The field shows what was typed when the config comes back
    assert.equal(bytesToGb(config.stop_at_uploaded), value);
  }
});

test('a limit that is off is not sent', () => {
  const config = buildFakerConfig({ stopAtUploadedGB: 1.3, stopAtSeedTimeHours: 1.1 });
  assert.equal(config.stop_at_uploaded, null);
  assert.equal(config.stop_at_downloaded, null);
  assert.equal(config.stop_at_seed_time, null);
  assert.equal(bytesToGb(null), 0);
});

test('the archive choice is sent and read back', () => {
  const config = buildFakerConfig({ archiveOnDelete: true, archiveDir: ' /data/archive ' });
  assert.equal(config.archive_on_delete, true);
  assert.equal(config.archive_dir, '/data/archive');
  const instance = mapServerInstance({ id: '1', config, stats: {}, torrent: {} });
  assert.equal(instance.archiveOnDelete, true);
  assert.equal(instance.archiveDir, '/data/archive');

  const off = buildFakerConfig({});
  assert.equal(off.archive_on_delete, false);
  assert.equal(off.archive_dir, null);
});

test('a limit that is off does not propose 0, which would be reached at once', () => {
  const instance = mapServerInstance({
    id: '1',
    config: buildFakerConfig({}),
    stats: {},
    torrent: {},
  });
  assert.equal(instance.stopAtSeedTimeEnabled, false);
  assert.equal(instance.stopAtSeedTimeHours, 24);
  assert.equal(instance.stopAtUploadedGB, 10);
  assert.equal(instance.stopAtDownloadedGB, 10);
});
