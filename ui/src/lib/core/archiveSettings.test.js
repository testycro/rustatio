import assert from 'node:assert/strict';
import test from 'node:test';

import {
  describeDeleteFailures,
  isArchiveIncomplete,
  normalizeArchiveSettings,
  resolveArchiveDir,
} from './archiveSettings.js';

test('normalizeArchiveSettings tolerates missing or broken data', () => {
  assert.deepEqual(normalizeArchiveSettings(null), { enabled: false, dir: '' });
  assert.deepEqual(normalizeArchiveSettings('{not json'), { enabled: false, dir: '' });
  assert.deepEqual(normalizeArchiveSettings('{"enabled":true,"dir":"  /archive  "}'), {
    enabled: true,
    dir: '/archive',
  });
  assert.deepEqual(normalizeArchiveSettings({ enabled: 'yes', dir: 42 }), {
    enabled: false,
    dir: '',
  });
});

test('resolveArchiveDir only returns a folder when archiving is usable', () => {
  assert.equal(resolveArchiveDir({ enabled: true, dir: '/a' }), '/a');
  assert.equal(resolveArchiveDir({ enabled: false, dir: '/a' }), null);
  assert.equal(resolveArchiveDir({ enabled: true, dir: '   ' }), null);
  assert.equal(resolveArchiveDir({ enabled: true, dir: '/a' }, false), null);
});

test('isArchiveIncomplete flags a checked box without folder', () => {
  assert.equal(isArchiveIncomplete({ enabled: true, dir: '' }), true);
  assert.equal(isArchiveIncomplete({ enabled: true, dir: '/a' }), false);
  assert.equal(isArchiveIncomplete({ enabled: false, dir: '' }), false);
  assert.equal(isArchiveIncomplete({ enabled: true, dir: '' }, false), false);
});

test('describeDeleteFailures summarizes failures', () => {
  assert.equal(describeDeleteFailures(null), '');
  assert.equal(describeDeleteFailures({ succeeded: [1], failed: [] }), '');
  assert.equal(
    describeDeleteFailures({
      failed: [
        { id: 1, error: 'Failed to archive torrent file: denied' },
        { id: 2, error: 'Failed to archive torrent file: denied' },
      ],
    }),
    '2 instance(s) were not deleted:\nFailed to archive torrent file: denied'
  );
});
