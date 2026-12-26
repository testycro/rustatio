import { t } from '../i18n/index.js';
import { PRESET_FIELD_GROUPS, clientPort } from './presetEditor.js';

// Read-only view of a preset: every setting it holds, grouped like the editor. A setting the
// preset does not hold is left out, since applying the preset does not change it.

const has = (settings, key) => settings[key] !== undefined && settings[key] !== null;

const yesNo = value => (value ? t('Yes') : t('No'));

const FIELDS = new Map(
  PRESET_FIELD_GROUPS.flatMap(group => group.fields).map(field => [field.key, field])
);

// "Stop at X" checkbox and the value it enables: one row.
const TOGGLED_VALUES = {
  stopAtRatioEnabled: 'stopAtRatio',
  stopAtUploadedEnabled: 'stopAtUploadedGB',
  stopAtDownloadedEnabled: 'stopAtDownloadedGB',
  stopAtSeedTimeEnabled: 'stopAtSeedTimeHours',
  randomizeRates: 'randomRangePercent',
  randomizeRatio: 'randomRatioRangePercent',
};
const MERGED = new Set(Object.values(TOGGLED_VALUES));

function format(field, value) {
  if (field.type === 'select') {
    return field.options.find(option => option.value === value)?.label ?? String(value);
  }
  if (field.type !== 'number') return yesNo(value);
  return field.unit ? `${value} ${field.unit}` : String(value);
}

// Whether the option this field depends on is switched off by the preset.
function isOff(field, settings) {
  return [field.showWhen, field.andShowWhen].some(key => key && settings[key] === false);
}

function fieldRow(field, settings) {
  const { key } = field;
  if (!has(settings, key) || MERGED.has(key) || isOff(field, settings)) return null;

  const valueKey = TOGGLED_VALUES[key];
  if (valueKey) {
    let value = yesNo(settings[key]);
    if (settings[key] && has(settings, valueKey)) {
      value = format(FIELDS.get(valueKey), settings[valueKey]);
      if (key === 'randomizeRates' || key === 'randomizeRatio') value = `±${value}`;
    }
    return { key, label: field.label, value };
  }

  if (field.type === 'archive') {
    if (settings.postStopAction !== 'delete_instance') return null;
    const dir = settings[key] && settings[field.dirKey];
    return { key, label: field.label, value: dir || yesNo(settings[key]) };
  }

  return { key, label: field.label, value: format(field, settings[key]) };
}

function clientRows(settings, definitions) {
  const chosen = definitions.find(definition => definition.id === settings.selectedClient);
  const rows = [];

  if (settings.selectedClient) {
    rows.push({
      key: 'selectedClient',
      label: t('Client'),
      value: chosen?.name || settings.selectedClient,
    });
    const version = settings.selectedClientVersion;
    if (version) {
      const value = settings.useLatestClientVersion ? `${version} (${t('latest')})` : version;
      rows.push({ key: 'selectedClientVersion', label: t('Version'), value });
    }
  } else {
    rows.push({ key: 'selectedClient', label: t('Client'), value: t('Default client') });
  }

  const port = has(settings, 'port')
    ? String(settings.port)
    : t('Port of the client ({port})', { port: clientPort(settings, definitions) });
  rows.push({ key: 'port', label: t('Port'), value: port });

  if (has(settings, 'vpnPortSync')) {
    rows.push({
      key: 'vpnPortSync',
      label: t('Sync the port with the VPN'),
      value: yesNo(settings.vpnPortSync),
    });
  }
  return rows;
}

// [{ id, title, rows: [{ key, label, value }] }], without the empty groups.
export function summarizePreset(settings = {}, definitions = []) {
  const groups = PRESET_FIELD_GROUPS.map(group => ({
    id: group.id,
    title: group.title,
    rows: group.fields.map(field => fieldRow(field, settings)).filter(Boolean),
  }));
  const client = { id: 'client', title: t('Client'), rows: clientRows(settings, definitions) };
  return [client, ...groups].filter(group => group.rows.length > 0);
}
