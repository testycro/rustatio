import { t } from '../i18n/index.js';
import {
  FALLBACK_PORT,
  defaultClientDefinition,
  resolvePresetClient,
} from '../clients/clientCatalog.js';
import { PRESET_INSTANCE_KEYS } from './customPreset.js';

// Pure helpers of the custom preset editor: the fields it shows, the draft being edited, its
// validation and the preset built from it.

// Values shown for a setting a saved preset does not hold (same as a new instance).
// No client means "the default client" (and its version). No port means "the port of the
// client".
export const PRESET_DEFAULTS = Object.freeze({
  selectedClient: '',
  selectedClientVersion: null,
  useLatestClientVersion: true,
  uploadRate: 50,
  downloadRate: 100,
  port: null,
  vpnPortSync: false,
  completionPercent: 0,
  randomizeRates: true,
  randomRangePercent: 20,
  updateIntervalSeconds: 5,
  scrapeInterval: 60,
  progressiveRatesEnabled: false,
  targetUploadRate: 100,
  targetDownloadRate: 200,
  progressiveDurationHours: 1,
  stopAtRatioEnabled: false,
  stopAtRatio: 2,
  randomizeRatio: false,
  randomRatioRangePercent: 10,
  stopAtUploadedEnabled: false,
  stopAtUploadedGB: 10,
  stopAtDownloadedEnabled: false,
  stopAtDownloadedGB: 10,
  stopAtSeedTimeEnabled: false,
  stopAtSeedTimeHours: 24,
  idleWhenNoLeechers: false,
  idleWhenNoSeeders: false,
  postStopAction: 'idle',
  archiveOnDelete: false,
  archiveDir: '',
  trackerErrorAction: 'retry',
});

const POST_STOP_OPTIONS = [
  { value: 'idle', label: t('Continue (idle)') },
  { value: 'stop_seeding', label: t('Stop') },
  { value: 'delete_instance', label: t('Delete instance') },
];

const TRACKER_ERROR_OPTIONS = [
  { value: 'retry', label: t('Keep running, retry every 30s') },
  { value: 'stop', label: t('Stop') },
];

// Port of the preset: shown with the client. Left empty, the port of the client is used.
export const PORT_FIELD = Object.freeze({
  key: 'port',
  label: t('Port'),
  type: 'number',
  min: 1,
  max: 65535,
  integer: true,
});

// Fields of the editor, by group. `showWhen` hides a field until a checkbox is ticked.
// The client, its version, its port and the VPN sync are handled apart (they depend on the saved
// clients).
export const PRESET_FIELD_GROUPS = Object.freeze([
  {
    id: 'rates',
    title: t('Rates'),
    fields: [
      { key: 'uploadRate', label: t('Upload rate'), type: 'number', unit: 'KB/s', min: 0 },
      { key: 'downloadRate', label: t('Download rate'), type: 'number', unit: 'KB/s', min: 0 },
      {
        key: 'completionPercent',
        label: t('Initial completion'),
        type: 'number',
        unit: '%',
        min: 0,
        max: 100,
      },
      {
        key: 'updateIntervalSeconds',
        label: t('Update interval'),
        type: 'number',
        unit: 's',
        min: 1,
        integer: true,
      },
      { key: 'scrapeInterval', label: t('Scrape interval'), type: 'number', unit: 's', min: 1 },
    ],
  },
  {
    id: 'randomization',
    title: t('Randomization'),
    fields: [
      { key: 'randomizeRates', label: t('Randomize rates'), type: 'boolean' },
      {
        key: 'randomRangePercent',
        label: t('Range'),
        type: 'number',
        unit: '%',
        min: 0,
        max: 100,
        showWhen: 'randomizeRates',
      },
    ],
  },
  {
    id: 'progressive',
    title: t('Progressive rates'),
    fields: [
      { key: 'progressiveRatesEnabled', label: t('Ramp the rates up'), type: 'boolean' },
      {
        key: 'targetUploadRate',
        label: t('Target upload rate'),
        type: 'number',
        unit: 'KB/s',
        min: 0,
        showWhen: 'progressiveRatesEnabled',
      },
      {
        key: 'targetDownloadRate',
        label: t('Target download rate'),
        type: 'number',
        unit: 'KB/s',
        min: 0,
        showWhen: 'progressiveRatesEnabled',
      },
      {
        key: 'progressiveDurationHours',
        label: t('Duration'),
        type: 'number',
        unit: 'h',
        min: 0,
        showWhen: 'progressiveRatesEnabled',
      },
    ],
  },
  {
    id: 'stop',
    title: t('Stop conditions'),
    fields: [
      { key: 'stopAtRatioEnabled', label: t('Stop at ratio'), type: 'boolean' },
      {
        key: 'stopAtRatio',
        label: t('Ratio'),
        type: 'number',
        min: 0,
        showWhen: 'stopAtRatioEnabled',
      },
      {
        key: 'randomizeRatio',
        label: t('Randomize the ratio'),
        type: 'boolean',
        showWhen: 'stopAtRatioEnabled',
      },
      {
        key: 'randomRatioRangePercent',
        label: t('Ratio range'),
        type: 'number',
        unit: '%',
        min: 0,
        max: 100,
        showWhen: 'randomizeRatio',
        andShowWhen: 'stopAtRatioEnabled',
      },
      { key: 'stopAtUploadedEnabled', label: t('Stop at uploaded'), type: 'boolean' },
      {
        key: 'stopAtUploadedGB',
        label: t('Uploaded'),
        type: 'number',
        unit: 'GB',
        min: 0,
        showWhen: 'stopAtUploadedEnabled',
      },
      { key: 'stopAtDownloadedEnabled', label: t('Stop at downloaded'), type: 'boolean' },
      {
        key: 'stopAtDownloadedGB',
        label: t('Downloaded'),
        type: 'number',
        unit: 'GB',
        min: 0,
        showWhen: 'stopAtDownloadedEnabled',
      },
      { key: 'stopAtSeedTimeEnabled', label: t('Stop at seed time'), type: 'boolean' },
      {
        key: 'stopAtSeedTimeHours',
        label: t('Seed time'),
        type: 'number',
        unit: 'h',
        min: 0,
        showWhen: 'stopAtSeedTimeEnabled',
      },
      { key: 'idleWhenNoLeechers', label: t('Idle when there are no leechers'), type: 'boolean' },
      { key: 'idleWhenNoSeeders', label: t('Idle when there are no seeders'), type: 'boolean' },
      {
        key: 'postStopAction',
        label: t('When conditions are met'),
        type: 'select',
        options: POST_STOP_OPTIONS,
      },
      {
        key: 'archiveOnDelete',
        label: t('Archive the torrent file instead of deleting it'),
        type: 'archive',
        dirKey: 'archiveDir',
        visible: settings => settings.postStopAction === 'delete_instance',
      },
      {
        key: 'trackerErrorAction',
        label: t('On tracker error'),
        type: 'select',
        options: TRACKER_ERROR_OPTIONS,
      },
    ],
  },
]);

const ALL_FIELDS = PRESET_FIELD_GROUPS.flatMap(group => group.fields);
const EDITABLE_KEYS = [...PRESET_INSTANCE_KEYS, 'useLatestClientVersion'];

// Whether a field is shown with the current values of the draft.
export function isFieldVisible(field, settings) {
  if (field.visible && !field.visible(settings)) return false;
  if (field.showWhen && !settings[field.showWhen]) return false;
  if (field.andShowWhen && !settings[field.andShowWhen]) return false;
  return true;
}

// Draft of the editor: the name, the description and every setting (the ones the preset does
// not hold get the value of a new instance). A chosen client shows the version and the port the
// preset really uses (see resolvePresetClient). No client, or one that was deleted, shows as
// "default client": the editor then shows the version of the default client. The port stays as
// saved (empty: the port of the client).
export function createPresetDraft(preset, definitions = []) {
  const saved = preset?.settings || {};
  const settings = { ...PRESET_DEFAULTS };

  for (const key of EDITABLE_KEYS) {
    if (saved[key] !== undefined && saved[key] !== null) settings[key] = saved[key];
  }
  // Names used before the "idle" wording
  if (saved.idleWhenNoLeechers == null && saved.stopWhenNoLeechers != null) {
    settings.idleWhenNoLeechers = saved.stopWhenNoLeechers;
  }
  if (saved.idleWhenNoSeeders == null && saved.stopWhenNoSeeders != null) {
    settings.idleWhenNoSeeders = saved.stopWhenNoSeeders;
  }
  // A preset saved without version follows the latest one
  settings.selectedClientVersion = saved.selectedClientVersion ?? null;

  const chosen = definitions.find(definition => definition.id === settings.selectedClient);
  if (settings.selectedClient && (chosen || definitions.length === 0)) {
    const { selectedClient, selectedClientVersion } = resolvePresetClient(settings, definitions);
    Object.assign(settings, { selectedClient, selectedClientVersion });
  } else {
    Object.assign(settings, defaultClientShown(definitions));
  }

  return {
    name: typeof preset?.name === 'string' ? preset.name : '',
    description: typeof preset?.description === 'string' ? preset.description : '',
    settings,
  };
}

// What the editor shows for a preset without client: the default client's version (greyed out),
// with no client chosen.
export function defaultClientShown(definitions = []) {
  const resolved = resolvePresetClient({}, definitions);
  return { selectedClient: '', selectedClientVersion: resolved.selectedClientVersion ?? null };
}

// Port used when the preset has none: the one of its client (the default client without client).
export function clientPort(settings = {}, definitions = []) {
  const chosen = definitions.find(definition => definition.id === settings.selectedClient);
  const definition = chosen || defaultClientDefinition(definitions);
  return definition?.default_port ?? FALLBACK_PORT;
}

// Name of the default client, for the "Default client" choice of the editor.
export function defaultClientName(definitions = []) {
  const definition = defaultClientDefinition(definitions);
  return definition ? definition.name || definition.id : '';
}

function checkNumber(field, value) {
  if (typeof value !== 'number' || !Number.isFinite(value)) {
    return t('{label} must be a number.', { label: field.label });
  }
  if (field.integer && !Number.isInteger(value)) {
    return t('{label} must be a whole number.', { label: field.label });
  }
  if (field.min !== undefined && value < field.min) {
    return t('{label} must be at least {min}.', { label: field.label, min: field.min });
  }
  if (field.max !== undefined && value > field.max) {
    return t('{label} must be at most {max}.', { label: field.label, max: field.max });
  }
  return '';
}

// First problem of a draft, or '' when it can be saved. Hidden fields are not checked.
export function validatePresetDraft(draft) {
  if (!draft?.name?.trim()) return t('Please enter a preset name.');

  const settings = draft.settings || {};
  if (settings.port != null && settings.port !== '') {
    const problem = checkNumber(PORT_FIELD, settings.port);
    if (problem) return problem;
  }

  for (const field of ALL_FIELDS) {
    if (field.type !== 'number' || !isFieldVisible(field, settings)) continue;
    const problem = checkNumber(field, settings[field.key]);
    if (problem) return problem;
  }
  return '';
}

// The preset to save: same id, icon and creation date, with the edited name, description and
// settings. Only known settings are kept (a legacy or unknown key never survives an edit).
export function buildEditedPreset(preset, draft, definitions = []) {
  const problem = validatePresetDraft(draft);
  if (problem) throw new Error(problem);

  const settings = {};
  for (const key of EDITABLE_KEYS) {
    if (draft.settings[key] !== undefined) settings[key] = draft.settings[key];
  }

  // Without client, the version is the default client's: none is saved. Without port, the port
  // of the client is used.
  if (!settings.selectedClient) {
    delete settings.selectedClient;
    delete settings.selectedClientVersion;
  }
  if (settings.port == null || settings.port === '') delete settings.port;

  return {
    ...preset,
    name: draft.name.trim(),
    description: (draft.description ?? '').trim(),
    custom: true,
    settings: settings.selectedClient ? withResolvedVersion(settings, definitions) : settings,
  };
}

// The client and the version the preset really uses; the port is left as chosen.
function withResolvedVersion(settings, definitions) {
  const { selectedClient, selectedClientVersion } = resolvePresetClient(settings, definitions);
  return { ...settings, selectedClient, selectedClientVersion };
}

// Name of a copy that no other preset uses: "Name (copy)", then "Name (copy 2)", ...
export function uniqueCopyName(name, existingNames = []) {
  const taken = new Set(existingNames.map(item => String(item).trim().toLowerCase()));
  const base = String(name ?? '').trim() || t('Preset');

  let candidate = `${base} (copy)`;
  for (let counter = 2; taken.has(candidate.toLowerCase()); counter += 1) {
    candidate = `${base} (copy ${counter})`;
  }
  return candidate;
}

// A new custom preset with the content of `preset` (custom or built-in). It is never the
// default preset: that is tied to the id of the preset it was made from. What only belongs to
// the built-in presets (tips, "recommended") is not copied.
export function buildDuplicatedPreset(preset, { id, now = new Date(), existingNames = [] } = {}) {
  if (!preset?.settings) {
    throw new Error(t('Preset not found.'));
  }

  // eslint-disable-next-line no-unused-vars
  const { tips, recommended, isDefault, ...kept } = preset;
  return {
    ...kept,
    id: id || `custom-${Date.now()}`,
    name: uniqueCopyName(preset.name, existingNames),
    custom: true,
    created_at: typeof now?.toISOString === 'function' ? now.toISOString() : preset.created_at,
    // JSON clone: `preset` may be a Svelte state proxy, which structuredClone refuses
    settings: JSON.parse(JSON.stringify(preset.settings)),
  };
}
