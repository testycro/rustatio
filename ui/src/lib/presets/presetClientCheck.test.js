import assert from 'node:assert/strict';
import test from 'node:test';

import {
  applyPresetClientFallback,
  describePresetClientProblem,
  inspectPresetClient,
} from './presetClientCheck.js';

const definitions = [
  { id: 'qbittorrent', name: 'qBittorrent', versions: ['4.5.0', '4.6.1'], is_default: true },
  { id: 'transmission', name: 'Transmission', versions: ['3.00', '4.0.5'] },
];

test('a preset with an installed client has no problem', () => {
  assert.equal(inspectPresetClient({ selectedClient: 'transmission' }, definitions), null);
  assert.equal(
    inspectPresetClient(
      {
        selectedClient: 'transmission',
        selectedClientVersion: '3.00',
        useLatestClientVersion: false,
      },
      definitions
    ),
    null
  );
});

test('nothing to check without a client or without the list of clients', () => {
  assert.equal(inspectPresetClient({}, definitions), null);
  assert.equal(inspectPresetClient({ selectedClient: 'x' }, []), null);
  assert.equal(inspectPresetClient({ selectedClient: 'x' }, null), null);
});

test('a missing client falls back to the default client', () => {
  const problem = inspectPresetClient(
    { selectedClient: 'utorrent', selectedClientVersion: '3.5.5' },
    definitions
  );

  assert.equal(problem.kind, 'missing-client');
  assert.equal(problem.clientId, 'utorrent');
  assert.equal(problem.fallbackClientId, 'qbittorrent');
  assert.equal(problem.fallbackVersion, '4.6.1');
  assert.match(describePresetClientProblem(problem), /"utorrent 3\.5\.5".*not installed/);
  assert.match(describePresetClientProblem(problem), /default client \(qBittorrent 4\.6\.1\)/);

  const settings = applyPresetClientFallback(
    { selectedClient: 'utorrent', selectedClientVersion: '3.5.5', useLatestClientVersion: false },
    problem
  );
  assert.equal(settings.selectedClient, 'qbittorrent');
  assert.equal(settings.selectedClientVersion, '4.6.1');
  assert.equal(settings.useLatestClientVersion, true);
});

test('a pinned version that is gone falls back to the latest of the same client', () => {
  const problem = inspectPresetClient(
    {
      selectedClient: 'transmission',
      selectedClientVersion: '2.94',
      useLatestClientVersion: false,
    },
    definitions
  );

  assert.equal(problem.kind, 'missing-version');
  assert.equal(problem.fallbackClientId, 'transmission');
  assert.equal(problem.fallbackVersion, '4.0.5');
  assert.match(describePresetClientProblem(problem), /transmission 2\.94/);

  const settings = applyPresetClientFallback(
    {
      selectedClient: 'transmission',
      selectedClientVersion: '2.94',
      useLatestClientVersion: false,
    },
    problem
  );
  assert.equal(settings.selectedClient, 'transmission');
  assert.equal(settings.selectedClientVersion, '4.0.5');
  assert.equal(settings.useLatestClientVersion, false);
});

test('an unknown version is no problem when the preset follows the latest version', () => {
  assert.equal(
    inspectPresetClient(
      {
        selectedClient: 'transmission',
        selectedClientVersion: '2.94',
        useLatestClientVersion: true,
      },
      definitions
    ),
    null
  );
  assert.equal(
    inspectPresetClient(
      { selectedClient: 'transmission', selectedClientVersion: '2.94' },
      definitions
    ),
    null
  );
});
