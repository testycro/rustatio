import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  compareVersions,
  defaultClientDefinition,
  getClientCatalog,
  latestVersion,
  resolvePresetClient,
  setClientCatalog,
  preferredVersion,
} from './clientCatalog.js';

const definitions = [
  {
    id: 'qbittorrent',
    default_version: '5.0.4',
    versions: ['5.1.0', '5.0.4'],
    default_port: 6881,
    is_default: true,
  },
  {
    id: 'transmission',
    default_version: '4.0.5',
    versions: ['3.00', '4.0.5', '4.1.4', '4.0.6'],
    default_port: 51413,
  },
];

test('versions are compared number by number', () => {
  assert.ok(compareVersions('4.1.4', '4.0.6') > 0);
  assert.ok(compareVersions('3.00', '4.0.5') < 0);
  assert.ok(compareVersions('2.94', '2.93') > 0);
  assert.ok(compareVersions('5.1', '5.1.0') === 0);
  assert.ok(compareVersions('1.2.10', '1.2.9') > 0);
});

test('the latest version does not depend on the order of the list', () => {
  assert.equal(latestVersion(definitions[1]), '4.1.4');
  assert.equal(latestVersion({ default_version: '1.0', versions: [] }), '1.0');
  assert.equal(latestVersion(null), null);
});

test('the default client is the flagged one, else the first', () => {
  assert.equal(defaultClientDefinition(definitions).id, 'qbittorrent');
  assert.equal(defaultClientDefinition([definitions[1]]).id, 'transmission');
  assert.equal(defaultClientDefinition([]), null);
});

test('presets use the latest version of their client by default', () => {
  const resolved = resolvePresetClient(
    { selectedClient: 'transmission', selectedClientVersion: '4.0.5', uploadRate: 700 },
    definitions
  );
  assert.equal(resolved.selectedClient, 'transmission');
  assert.equal(resolved.selectedClientVersion, '4.1.4');
  assert.equal(resolved.uploadRate, 700);
});

test('a custom preset can keep its own version', () => {
  const settings = {
    selectedClient: 'transmission',
    selectedClientVersion: '4.0.5',
    useLatestClientVersion: false,
  };
  assert.equal(resolvePresetClient(settings, definitions).selectedClientVersion, '4.0.5');

  // a version that is no longer listed is replaced by the latest one
  const removed = { ...settings, selectedClientVersion: '1.0.0' };
  assert.equal(resolvePresetClient(removed, definitions).selectedClientVersion, '4.1.4');
});

test('a client that no longer exists is replaced by the default client', () => {
  for (const useLatestClientVersion of [true, false, undefined]) {
    const resolved = resolvePresetClient(
      { selectedClient: 'deluge', selectedClientVersion: '2.1.1', useLatestClientVersion, port: 1 },
      definitions
    );
    assert.equal(resolved.selectedClient, 'qbittorrent');
    assert.equal(resolved.selectedClientVersion, '5.0.4');
    assert.equal(resolved.port, 1);
  }
});

test('a preset without client takes the default client and its default version', () => {
  const resolved = resolvePresetClient(
    { uploadRate: 10, port: 1234, selectedClientVersion: '9.9' },
    definitions
  );
  assert.equal(resolved.selectedClient, 'qbittorrent');
  assert.equal(resolved.selectedClientVersion, '5.0.4');
  assert.equal(resolved.port, 1234);
  assert.equal(resolved.uploadRate, 10);
  // Without port in the preset: the port of the default client
  assert.equal(resolvePresetClient({}, definitions).port, 6881);
});

test('the port of a preset with a client wins over the port of the client', () => {
  const withPort = resolvePresetClient({ selectedClient: 'transmission', port: 7000 }, definitions);
  assert.equal(withPort.port, 7000);
  const withoutPort = resolvePresetClient({ selectedClient: 'transmission' }, definitions);
  assert.equal(withoutPort.port, 51413);
});

test('nothing changes without catalog', () => {
  const noClient = { uploadRate: 10 };
  assert.deepEqual(resolvePresetClient(noClient, []), noClient);
  const settings = { selectedClient: 'deluge', selectedClientVersion: '2.1.1' };
  assert.deepEqual(resolvePresetClient(settings, []), settings);
});

test('without catalog, a preset without version does not keep the previous version', () => {
  assert.deepEqual(resolvePresetClient({ selectedClient: 'transmission' }, []), {
    selectedClient: 'transmission',
    selectedClientVersion: null,
  });
});

test('the catalog keeps valid definitions only', () => {
  setClientCatalog([definitions[0], null, { name: 'no id' }]);
  assert.deepEqual(getClientCatalog(), [definitions[0]]);
  setClientCatalog(undefined);
  assert.deepEqual(getClientCatalog(), []);
});

test('preferredVersion follows the default version chosen for the client', () => {
  const definitions = [{ id: 'qbittorrent', default_version: '5.3.0' }];
  const versions = ['5.3.2', '5.3.1', '5.3.0'];
  assert.equal(preferredVersion('qbittorrent', versions, definitions), '5.3.0');
  assert.equal(preferredVersion('qbittorrent', ['5.3.2'], definitions), '5.3.2');
  assert.equal(preferredVersion('transmission', versions, definitions), '5.3.2');
});
