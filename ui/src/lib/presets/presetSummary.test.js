import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { summarizePreset } from './presetSummary.js';

const rows = settings =>
  Object.fromEntries(
    summarizePreset(settings).flatMap(group => group.rows.map(row => [row.key, row.value]))
  );

describe('summarizePreset', () => {
  it('shows a ticked option with its value on one row', () => {
    const shown = rows({
      stopAtRatioEnabled: true,
      stopAtRatio: 1.5,
      randomizeRates: true,
      randomRangePercent: 25,
    });
    assert.equal(shown.stopAtRatioEnabled, '1.5');
    assert.equal(shown.randomizeRates, '±25 %');
    assert.equal(shown.stopAtRatio, undefined);
  });

  it('hides what depends on a switched off option', () => {
    const shown = rows({ progressiveRatesEnabled: false, targetUploadRate: 100 });
    assert.equal(shown.progressiveRatesEnabled, 'No');
    assert.equal(shown.targetUploadRate, undefined);
  });

  it('leaves out the settings the preset does not hold', () => {
    const shown = rows({ uploadRate: 700 });
    assert.equal(shown.uploadRate, '700 KB/s');
    assert.equal(shown.downloadRate, undefined);
  });
});
