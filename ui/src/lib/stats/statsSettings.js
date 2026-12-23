import { writable } from 'svelte/store';

// Settings of the Statistics page, persisted between restarts.
const STORAGE_KEY = 'rustatio-stats-settings';

// The settings are saved even when the user never touched them. Before version 2 a stop ratio of
// 5 is therefore the old default, not a choice.
const VERSION = 2;
const OLD_DEFAULT_STOP_RATIO = 5;

// 1 Gbps fibre by default (symmetrical).
export const DEFAULT_STATS_SETTINGS = Object.freeze({
  uploadMbps: 1000,
  downloadMbps: 1000,
  groupBy: 'announce', // 'announce' (full announce URL) or 'host' (tracker host)
  includeRandomMargin: true,
  maxStopRatio: 2, // "Don't overdo it": ratio proposed as the stop condition
});

// Torrent rates are expressed in KB/s with 1 KB = 1024 bytes (see the faker),
// a line speed is expressed in Mbit/s with 1 Mbit = 1 000 000 bits.
const KBPS_PER_MBPS = 1_000_000 / 8 / 1024;

export function mbpsToKBps(mbps) {
  return mbps * KBPS_PER_MBPS;
}

export function kbpsToMbps(kbps) {
  return kbps / KBPS_PER_MBPS;
}

function positive(value, fallback) {
  const number = Number(value);
  return Number.isFinite(number) && number > 0 ? number : fallback;
}

export function normalizeStatsSettings(raw) {
  let parsed = raw;
  if (typeof raw === 'string') {
    try {
      parsed = JSON.parse(raw);
    } catch {
      parsed = null;
    }
  }
  const source = parsed && typeof parsed === 'object' ? parsed : {};
  return {
    uploadMbps: positive(source.uploadMbps, DEFAULT_STATS_SETTINGS.uploadMbps),
    downloadMbps: positive(source.downloadMbps, DEFAULT_STATS_SETTINGS.downloadMbps),
    groupBy: source.groupBy === 'host' ? 'host' : 'announce',
    includeRandomMargin: source.includeRandomMargin !== false,
    maxStopRatio: positive(source.maxStopRatio, DEFAULT_STATS_SETTINGS.maxStopRatio),
  };
}

// Limits in KB/s, as used by the torrent rates.
export function settingsToLimits(settings) {
  const normalized = normalizeStatsSettings(settings);
  return {
    uploadKBps: mbpsToKBps(normalized.uploadMbps),
    downloadKBps: mbpsToKBps(normalized.downloadMbps),
  };
}

export function readStatsSettings(text) {
  const settings = normalizeStatsSettings(text);
  let version;
  try {
    version = JSON.parse(text)?.version;
  } catch {
    // Unreadable: the defaults are used
  }
  if (!version && settings.maxStopRatio === OLD_DEFAULT_STOP_RATIO) {
    settings.maxStopRatio = DEFAULT_STATS_SETTINGS.maxStopRatio;
  }
  return settings;
}

export function serializeStatsSettings(settings) {
  return JSON.stringify({ ...normalizeStatsSettings(settings), version: VERSION });
}

function load() {
  try {
    return readStatsSettings(localStorage.getItem(STORAGE_KEY));
  } catch {
    return normalizeStatsSettings(null);
  }
}

export const statsSettings = writable(load());

statsSettings.subscribe(value => {
  try {
    localStorage.setItem(STORAGE_KEY, serializeStatsSettings(value));
  } catch {
    // localStorage unavailable (private mode, tests)
  }
});
