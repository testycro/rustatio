import assert from 'node:assert/strict';
import test from 'node:test';

import {
  PRESET_DEFAULTS,
  PRESET_FIELD_GROUPS,
  buildDuplicatedPreset,
  buildEditedPreset,
  clientPort,
  createPresetDraft,
  isFieldVisible,
  uniqueCopyName,
  validatePresetDraft,
} from './presetEditor.js';
import { PRESET_INSTANCE_KEYS } from './customPreset.js';

const definitions = [
  {
    id: 'qbittorrent',
    name: 'qBittorrent',
    versions: ['4.5.0', '4.6.1'],
    default_version: '4.5.0',
    default_port: 6881,
    is_default: true,
  },
  { id: 'transmission', name: 'Transmission', versions: ['3.00', '4.0.5'], default_port: 51413 },
];

const preset = {
  id: 'custom-1',
  name: 'Mine',
  description: 'Old',
  icon: 'star',
  custom: true,
  created_at: '2026-01-01T00:00:00.000Z',
  settings: {
    selectedClient: 'transmission',
    selectedClientVersion: '3.00',
    useLatestClientVersion: false,
    uploadRate: 120,
    stopWhenNoLeechers: true,
    secret: 'must not survive',
  },
};

test('every editable setting of a preset has a field or is a client setting', () => {
  const fieldKeys = new Set(
    PRESET_FIELD_GROUPS.flatMap(group =>
      group.fields.flatMap(f => (f.dirKey ? [f.key, f.dirKey] : [f.key]))
    )
  );
  const handledApart = new Set(['selectedClient', 'selectedClientVersion', 'port', 'vpnPortSync']);
  for (const key of PRESET_INSTANCE_KEYS) {
    assert.ok(fieldKeys.has(key) || handledApart.has(key), `no field for ${key}`);
  }
  for (const key of fieldKeys) {
    assert.ok(key in PRESET_DEFAULTS, `no default for ${key}`);
  }
});

test('createPresetDraft fills the gaps and reads legacy names', () => {
  const draft = createPresetDraft(preset, definitions);

  assert.equal(draft.name, 'Mine');
  assert.equal(draft.settings.uploadRate, 120);
  assert.equal(draft.settings.downloadRate, PRESET_DEFAULTS.downloadRate);
  assert.equal(draft.settings.idleWhenNoLeechers, true);
  assert.equal(draft.settings.selectedClient, 'transmission');
  assert.equal(draft.settings.selectedClientVersion, '3.00');
  assert.equal('secret' in draft.settings, false);
});

test('createPresetDraft shows the latest version when the preset follows it', () => {
  const draft = createPresetDraft(
    { ...preset, settings: { ...preset.settings, useLatestClientVersion: true } },
    definitions
  );
  assert.equal(draft.settings.selectedClientVersion, '4.0.5');
});

test('createPresetDraft shows the default client when the saved one is gone', () => {
  const draft = createPresetDraft(
    { ...preset, settings: { ...preset.settings, selectedClient: 'deleted', port: 1 } },
    definitions
  );
  assert.equal(draft.settings.selectedClient, '');
  assert.equal(draft.settings.selectedClientVersion, '4.5.0');
  // The port of the preset is kept: it applies without client too
  assert.equal(draft.settings.port, 1);
});

test('an empty port stays empty and means the port of the client', () => {
  const draft = createPresetDraft(preset, definitions);
  assert.equal(draft.settings.port, null);
  assert.equal(clientPort(draft.settings, definitions), 51413);
  assert.equal(clientPort({ selectedClient: '' }, definitions), 6881);
  const edited = buildEditedPreset(preset, draft, definitions);
  assert.equal('port' in edited.settings, false);

  const withPort = createPresetDraft(
    { ...preset, settings: { ...preset.settings, port: 7000 } },
    definitions
  );
  assert.equal(withPort.settings.port, 7000);
});

test('a preset without client saves no version but keeps its port', () => {
  const draft = createPresetDraft(
    { ...preset, settings: { uploadRate: 5, port: 1234 } },
    definitions
  );
  assert.equal(draft.settings.selectedClient, '');
  assert.equal(validatePresetDraft(draft), '');
  const edited = buildEditedPreset(preset, draft, definitions);
  assert.equal('selectedClient' in edited.settings, false);
  assert.equal('selectedClientVersion' in edited.settings, false);
  assert.equal(edited.settings.port, 1234);
  assert.equal(edited.settings.uploadRate, 5);
});

test('validatePresetDraft reports the first problem', () => {
  const draft = createPresetDraft(preset, definitions);
  assert.equal(validatePresetDraft(draft), '');

  assert.match(validatePresetDraft({ ...draft, name: '   ' }), /name/);
  assert.match(
    validatePresetDraft({ ...draft, settings: { ...draft.settings, uploadRate: -1 } }),
    /Upload rate/
  );
  assert.match(
    validatePresetDraft({ ...draft, settings: { ...draft.settings, port: 70000 } }),
    /Port/
  );
  assert.match(
    validatePresetDraft({ ...draft, settings: { ...draft.settings, port: 80.5 } }),
    /whole number/
  );
  assert.match(
    validatePresetDraft({ ...draft, settings: { ...draft.settings, downloadRate: null } }),
    /Download rate/
  );
});

test('hidden fields are not validated', () => {
  const draft = createPresetDraft(preset, definitions);
  const settings = { ...draft.settings, stopAtRatioEnabled: false, stopAtRatio: -5 };
  assert.equal(validatePresetDraft({ ...draft, settings }), '');
  assert.equal(isFieldVisible({ showWhen: 'stopAtRatioEnabled' }, settings), false);
  assert.equal(
    isFieldVisible(
      { showWhen: 'randomizeRatio', andShowWhen: 'stopAtRatioEnabled' },
      { randomizeRatio: true, stopAtRatioEnabled: false }
    ),
    false
  );
});

test('buildEditedPreset keeps the identity and only the known settings', () => {
  const draft = createPresetDraft(preset, definitions);
  draft.name = '  Renamed ';
  draft.description = '';
  draft.settings.uploadRate = 300;

  const edited = buildEditedPreset(preset, draft, definitions);

  assert.equal(edited.id, 'custom-1');
  assert.equal(edited.icon, 'star');
  assert.equal(edited.created_at, preset.created_at);
  assert.equal(edited.custom, true);
  assert.equal(edited.name, 'Renamed');
  assert.equal(edited.description, '');
  assert.equal(edited.settings.uploadRate, 300);
  assert.equal(edited.settings.selectedClientVersion, '3.00');
  assert.equal('secret' in edited.settings, false);
  assert.equal('stopWhenNoLeechers' in edited.settings, false);
  assert.equal(edited.settings.idleWhenNoLeechers, true);
  // The original is untouched
  assert.equal(preset.settings.uploadRate, 120);
});

test('buildEditedPreset refuses an invalid draft', () => {
  const draft = createPresetDraft(preset, definitions);
  draft.name = '';
  assert.throws(() => buildEditedPreset(preset, draft, definitions), /name/);
});

test('buildEditedPreset follows the latest version when asked to', () => {
  const draft = createPresetDraft(preset, definitions);
  draft.settings.useLatestClientVersion = true;
  const edited = buildEditedPreset(preset, draft, definitions);
  assert.equal(edited.settings.selectedClientVersion, '4.0.5');
  assert.equal(edited.settings.useLatestClientVersion, true);
});

test('uniqueCopyName avoids the names already used', () => {
  assert.equal(uniqueCopyName('Mine', []), 'Mine (copy)');
  assert.equal(uniqueCopyName('Mine', ['Mine', 'mine (COPY)']), 'Mine (copy 2)');
  assert.equal(uniqueCopyName('Mine', ['Mine (copy)', 'Mine (copy 2)']), 'Mine (copy 3)');
  assert.equal(uniqueCopyName('  ', []), 'Preset (copy)');
});

test('buildDuplicatedPreset makes an independent copy', () => {
  const copy = buildDuplicatedPreset(preset, {
    id: 'custom-2',
    now: new Date('2026-12-18T10:00:00.000Z'),
    existingNames: ['Mine'],
  });

  assert.equal(copy.id, 'custom-2');
  assert.equal(copy.name, 'Mine (copy)');
  assert.equal(copy.description, 'Old');
  assert.equal(copy.icon, 'star');
  assert.equal(copy.custom, true);
  assert.equal(copy.created_at, '2026-12-18T10:00:00.000Z');
  assert.deepEqual(copy.settings, preset.settings);

  copy.settings.uploadRate = 1;
  assert.equal(preset.settings.uploadRate, 120);
  assert.equal(preset.id, 'custom-1');
});

test('buildDuplicatedPreset refuses a preset without settings', () => {
  assert.throws(() => buildDuplicatedPreset({ id: 'x', name: 'x' }), /not found/);
});

test('duplicating a built-in preset gives a plain custom preset, never the default one', () => {
  const builtIn = {
    id: 'balanced',
    name: 'Balanced',
    description: 'Built-in',
    icon: 'star',
    recommended: true,
    tips: ['a tip'],
    settings: { uploadRate: 80, selectedClient: 'qbittorrent' },
  };
  const copy = buildDuplicatedPreset(builtIn, { id: 'custom-1', existingNames: ['Balanced'] });
  assert.equal(copy.id, 'custom-1');
  assert.equal(copy.name, 'Balanced (copy)');
  assert.equal(copy.custom, true);
  assert.equal('tips' in copy, false);
  assert.equal('recommended' in copy, false);
  assert.equal('isDefault' in copy, false);
  assert.deepEqual(copy.settings, builtIn.settings);
  assert.notEqual(copy.settings, builtIn.settings);
});
