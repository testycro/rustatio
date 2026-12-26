import assert from 'node:assert/strict';
import test from 'node:test';

import {
  CLIENTS_EXPORT_TYPE,
  buildClientsExport,
  clientsExportFilename,
  describeClientsImport,
  parseClientsImport,
} from './clientTransfer.js';

const qbit = {
  id: 'qbittorrent',
  name: 'qBittorrent',
  default_version: '4.6.1',
  versions: ['4.6.1', '4.5.0'],
  default_port: 6881,
  is_default: true,
  peer_id_code: 'qB',
  user_agent: 'qBittorrent/{version}',
  version_scheme: 'major_minor_patch',
  fallback_version_code: null,
  num_want: 200,
  supports_compact: true,
  supports_crypto: true,
  http_version: 'http11',
};

const mine = { ...qbit, id: 'my-client', name: 'My Client', is_default: false, default_port: null };
const file = clients => JSON.stringify({ version: 1, type: CLIENTS_EXPORT_TYPE, clients });

test('export holds the clients without their default flag', () => {
  const data = buildClientsExport([qbit, mine], { now: new Date('2026-12-18T10:00:00.000Z') });

  assert.equal(data.type, CLIENTS_EXPORT_TYPE);
  assert.equal(data.version, 1);
  assert.equal(data.exportedAt, '2026-12-18T10:00:00.000Z');
  assert.equal(data.clients.length, 2);
  assert.equal('is_default' in data.clients[0], false);
  assert.equal(data.clients[1].default_port, null);
});

test('export filename follows the number of clients', () => {
  assert.equal(clientsExportFilename([mine]), 'rustatio-client-my-client.json');
  assert.equal(clientsExportFilename([qbit, mine]), 'rustatio-clients.json');
});

test('an exported file can be imported again', () => {
  const exported = JSON.stringify(buildClientsExport([qbit, mine]));
  const result = parseClientsImport(exported, []);

  assert.equal(result.error, undefined);
  assert.equal(result.clients.length, 2);
  assert.deepEqual(result.invalid, []);
  assert.equal(result.clients[0].definition.id, 'qbittorrent');
  // Never the default client, whatever the file says
  assert.ok(result.clients.every(item => item.definition.is_default === false));
});

test('a client identical to an installed one is skipped', () => {
  const result = parseClientsImport(file([qbit]), [qbit]);
  assert.deepEqual(result.clients, []);
  assert.deepEqual(result.skipped, [{ id: 'qbittorrent', reason: 'already installed' }]);
});

test('a different client with the same id is imported under another id', () => {
  const changed = {
    ...mine,
    id: 'qbittorrent',
    name: 'qBittorrent',
    user_agent: 'Other/{version}',
  };
  const result = parseClientsImport(file([changed, changed]), [qbit]);

  // The second one is identical to the first one just imported
  assert.equal(result.clients.length, 1);
  assert.equal(result.clients[0].originalId, 'qbittorrent');
  assert.equal(result.clients[0].definition.id, 'qbittorrent-imported');
  assert.equal(result.clients[0].definition.name, 'qBittorrent (imported)');
  assert.equal(result.skipped.length, 1);
});

test('importing the same file again does not add another copy', () => {
  const changed = {
    ...mine,
    id: 'qbittorrent',
    name: 'qBittorrent',
    user_agent: 'Other/{version}',
  };
  const first = parseClientsImport(file([changed]), [qbit]);
  assert.equal(first.clients.length, 1);

  const installed = [qbit, first.clients[0].definition];
  const second = parseClientsImport(file([changed]), installed);
  assert.deepEqual(second.clients, []);
  assert.equal(second.skipped.length, 1);
});

test('imported ids stay unique', () => {
  const a = { ...mine, id: 'qbittorrent', user_agent: 'A/{version}' };
  const b = { ...mine, id: 'qbittorrent', user_agent: 'B/{version}' };
  const result = parseClientsImport(file([a, b]), [qbit]);
  assert.deepEqual(
    result.clients.map(item => item.definition.id),
    ['qbittorrent-imported', 'qbittorrent-imported-2']
  );
});

test('invalid clients are reported and left out', () => {
  const result = parseClientsImport(
    file([
      { ...mine, id: 'Bad Id' },
      { ...mine, id: 'no-versions', versions: [] },
      { ...mine, id: 'bad-scheme', version_scheme: 'nope' },
      { ...mine, id: 'bad-port', default_port: 'abc' },
      'not an object',
      mine,
    ]),
    []
  );

  assert.equal(result.clients.length, 1);
  assert.equal(result.invalid.length, 5);
  assert.match(result.invalid[0].error, /Client ID/);
  assert.match(result.invalid[1].error, /version/i);
  assert.match(result.invalid[2].error, /version code/);
});

test('files that are not clients files are refused', () => {
  assert.match(parseClientsImport('{nope', []).error, /JSON/);
  assert.match(
    parseClientsImport('{"type":"rustatio-preset"}', []).error,
    /not a Rustatio\+\+ clients/
  );
  assert.match(parseClientsImport(file([]), []).error, /any client/);
});

test('a single client file is accepted', () => {
  const content = JSON.stringify({ type: CLIENTS_EXPORT_TYPE, client: mine });
  assert.equal(parseClientsImport(content, []).clients.length, 1);
});

test('unknown fields of a file never reach the client', () => {
  const result = parseClientsImport(file([{ ...mine, is_default: true, evil: '<x>' }]), []);
  assert.equal('evil' in result.clients[0].definition, false);
  assert.equal(result.clients[0].definition.is_default, false);
});

test('describeClientsImport summarizes the outcome', () => {
  const result = parseClientsImport(file([mine, qbit, { ...mine, id: 'Bad Id' }]), [qbit]);
  const summary = describeClientsImport(result, { imported: 1, failures: ['X: refused'] });

  assert.match(summary.message, /1 client imported/);
  assert.match(summary.message, /1 already installed/);
  assert.match(summary.error, /Bad Id/);
  assert.match(summary.error, /X: refused/);
});
