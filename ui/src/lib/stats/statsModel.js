import { mapServerInstance } from '../grid/serverInstanceMapper.js';
import { extractTrackerHost } from '../grid/trackerUtils.js';
import { getInstanceState } from '../core/status.js';
import { ratioOf } from '../core/aggregate.js';

// An instance "uses bandwidth" when it is announcing and transferring (or about to).
export const ACTIVE_STATES = new Set(['running', 'starting', 'idle']);

function toNumber(value, fallback = 0) {
  const number = Number(value);
  return Number.isFinite(number) ? number : fallback;
}

/**
 * Announce URL without query string (the passkey) or fragment, host in lower case and without
 * trailing slash. Two torrents of the same tracker give the same key even when the passkey
 * is passed as a query parameter.
 */
export function normalizeAnnounceUrl(value) {
  const raw = String(value ?? '').trim();
  if (!raw) return '';
  try {
    const parsed = new URL(raw);
    const path = parsed.pathname.replace(/\/+$/, '');
    // The host is only lowercased by the browser for http(s), not for udp
    return `${parsed.protocol}//${parsed.host.toLowerCase()}${path}`;
  } catch {
    return raw.split(/[?#]/)[0].replace(/\/+$/, '').toLowerCase();
  }
}

export function groupKeyOf(instance, groupBy = 'announce') {
  if (groupBy === 'host') return instance.host || instance.announceKey || '';
  return instance.announceKey || '';
}

function lowerState(stats) {
  const state = String(stats?.state ?? 'stopped').toLowerCase();
  if (state === 'running' && stats?.is_idling) return 'idle';
  return state;
}

function common(base, config, stats, torrent) {
  const announce = torrent?.announce || '';
  const size = toNumber(torrent?.total_size ?? torrent?.totalSize);
  const uploaded = toNumber(stats?.uploaded);
  // The configuration only holds the percentage the session started from
  const completionPercent = toNumber(stats?.torrent_completion ?? config.completionPercent);
  const completed = (size * completionPercent) / 100;
  return {
    id: String(base.id),
    name: torrent?.name || String(base.id),
    announce,
    announceKey: normalizeAnnounceUrl(announce),
    host: extractTrackerHost(announce),
    source: base.source || 'manual',
    uploaded,
    downloaded: toNumber(stats?.downloaded),
    size,
    completed,
    seconds: toNumber(stats?.elapsed_time?.secs ?? stats?.elapsed_time),
    ratio: size > 0 ? ratioOf(uploaded, completed) : toNumber(stats?.ratio),
    currentUp: toNumber(stats?.current_upload_rate),
    currentDown: toNumber(stats?.current_download_rate),
    client: config.selectedClient || '',
    clientVersion: config.selectedClientVersion || '',
    port: toNumber(config.port, 0),
    vpnPortSync: Boolean(config.vpnPortSync),
    uploadRate: toNumber(config.uploadRate),
    downloadRate: toNumber(config.downloadRate),
    randomizeRates: Boolean(config.randomizeRates),
    randomRangePercent: toNumber(config.randomRangePercent),
    progressiveRatesEnabled: Boolean(config.progressiveRatesEnabled),
    targetUploadRate: toNumber(config.targetUploadRate),
    targetDownloadRate: toNumber(config.targetDownloadRate),
    completionPercent,
    stopAtRatioEnabled: Boolean(config.stopAtRatioEnabled),
    stopAtRatio: toNumber(config.stopAtRatio, 2),
    randomizeRatio: Boolean(config.randomizeRatio),
    randomRatioRangePercent: toNumber(config.randomRatioRangePercent),
    stopAtUploadedEnabled: Boolean(config.stopAtUploadedEnabled),
    stopAtDownloadedEnabled: Boolean(config.stopAtDownloadedEnabled),
    stopAtSeedTimeEnabled: Boolean(config.stopAtSeedTimeEnabled),
  };
}

/** Instance as returned by the backend (`api.listInstances()`). */
export function fromServerInstance(serverInst) {
  const config = mapServerInstance(serverInst);
  const state = lowerState(serverInst.stats);
  return {
    ...common(serverInst, config, serverInst.stats, serverInst.torrent),
    state,
    active: ACTIVE_STATES.has(state),
  };
}

/** Instance of the frontend store (the only source in the browser/WASM build). */
export function fromStoreInstance(instance) {
  const state = getInstanceState(instance);
  return {
    ...common(instance, instance, instance.stats, instance.torrent),
    state,
    active: ACTIVE_STATES.has(state),
  };
}

/**
 * Merge backend instances with the frontend store: the backend wins, the store only fills in
 * what the backend does not know about (browser build keeps everything in the store).
 */
export function buildStatsInstances(serverInstances = [], storeInstances = []) {
  const result = [];
  const seen = new Set();
  for (const serverInst of serverInstances || []) {
    const model = fromServerInstance(serverInst);
    seen.add(model.id);
    result.push(model);
  }
  for (const instance of storeInstances || []) {
    if (!instance || seen.has(String(instance.id)) || !instance.torrent) continue;
    result.push(fromStoreInstance(instance));
  }
  return result;
}

function bump(map, key, init) {
  if (!map.has(key)) map.set(key, init());
  return map.get(key);
}

/** Global figures of the Statistics page. */
export function computeOverview(instances, { groupBy = 'announce', topN = 10 } = {}) {
  const states = {};
  const clients = new Map();
  const trackers = new Map();
  const sources = {};
  const totals = {
    count: instances.length,
    active: 0,
    uploaded: 0,
    downloaded: 0,
    size: 0,
    completed: 0,
    currentUp: 0,
    currentDown: 0,
  };

  for (const inst of instances) {
    states[inst.state] = (states[inst.state] || 0) + 1;
    sources[inst.source] = (sources[inst.source] || 0) + 1;
    totals.uploaded += inst.uploaded;
    totals.downloaded += inst.downloaded;
    totals.size += inst.size;
    totals.completed += inst.completed;
    if (inst.active) {
      totals.active += 1;
      totals.currentUp += inst.currentUp;
      totals.currentDown += inst.currentDown;
    }

    const clientKey = `${inst.client || '?'} ${inst.clientVersion || ''}`.trim();
    const client = bump(clients, clientKey, () => ({ key: clientKey, count: 0, active: 0 }));
    client.count += 1;
    if (inst.active) client.active += 1;

    const trackerKey = groupKeyOf(inst, groupBy) || '(unknown)';
    const tracker = bump(trackers, trackerKey, () => ({
      key: trackerKey,
      host: inst.host,
      count: 0,
      active: 0,
      uploaded: 0,
      downloaded: 0,
      currentUp: 0,
      currentDown: 0,
    }));
    tracker.count += 1;
    tracker.uploaded += inst.uploaded;
    tracker.downloaded += inst.downloaded;
    if (inst.active) {
      tracker.active += 1;
      tracker.currentUp += inst.currentUp;
      tracker.currentDown += inst.currentDown;
    }
  }

  const byCount = (a, b) => b.count - a.count || a.key.localeCompare(b.key);
  return {
    totals: {
      ...totals,
      ratio: ratioOf(totals.uploaded, totals.completed),
    },
    states,
    sources,
    clients: [...clients.values()].sort(byCount),
    trackers: [...trackers.values()].sort(byCount),
    topUploaded: [...instances]
      .filter(inst => inst.uploaded > 0)
      .sort((a, b) => b.uploaded - a.uploaded)
      .slice(0, topN),
  };
}

const CONFIG_FIELDS = {
  selectedClient: 'client_type',
  port: 'port',
  uploadRate: 'upload_rate',
  downloadRate: 'download_rate',
  targetUploadRate: 'target_upload_rate',
  targetDownloadRate: 'target_download_rate',
  randomizeRates: 'randomize_rates',
  randomRangePercent: 'random_range_percent',
  progressiveRatesEnabled: 'progressive_rates',
  completionPercent: 'completion_percent',
};

/**
 * Patch of a fix in the form the app expects. Only the changed settings are sent: the app keeps
 * the others as they are, even when the daemon changed them a moment ago.
 */
export function patchToConfig(patch) {
  const config = {};
  for (const [key, field] of Object.entries(CONFIG_FIELDS)) {
    if (key in patch) config[field] = patch[key];
  }
  if ('selectedClientVersion' in patch) {
    config.client_version = patch.selectedClientVersion || null;
  }
  if ('stopAtRatio' in patch) config.stop_at_ratio = patch.stopAtRatio;
  return config;
}

/** The other way round: a configuration of the app in the form of a patch, to describe it. */
export function configToPatch(config) {
  const patch = {};
  for (const [key, field] of Object.entries(CONFIG_FIELDS)) {
    // A setting going back to "not set" has nothing to show
    if ((config[field] ?? null) !== null) patch[key] = config[field];
  }
  if ('client_version' in config) patch.selectedClientVersion = config.client_version ?? '';
  if ('stop_at_ratio' in config) {
    patch.stopAtRatioEnabled = config.stop_at_ratio !== null;
    if (config.stop_at_ratio !== null) patch.stopAtRatio = config.stop_at_ratio;
  }
  return patch;
}
