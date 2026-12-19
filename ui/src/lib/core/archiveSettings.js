import { t } from '../i18n/index.js';
import { writable } from 'svelte/store';

// "Archive the torrent file when deleting" settings, persisted between restarts.
const STORAGE_KEY = 'rustatio-archive-settings';

export function normalizeArchiveSettings(raw) {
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
    enabled: source.enabled === true,
    dir: typeof source.dir === 'string' ? source.dir.trim() : '',
  };
}

// Folder to send to the backend, or null when archiving is off or not usable.
export function resolveArchiveDir(settings, supported = true) {
  if (!supported || !settings?.enabled) return null;
  const dir = typeof settings.dir === 'string' ? settings.dir.trim() : '';
  return dir || null;
}

// The checkbox is checked but there is no folder to archive to.
export function isArchiveIncomplete(settings, supported = true) {
  return Boolean(supported && settings?.enabled && !String(settings.dir ?? '').trim());
}

function load() {
  try {
    return normalizeArchiveSettings(localStorage.getItem(STORAGE_KEY));
  } catch {
    return normalizeArchiveSettings(null);
  }
}

export const archiveSettings = writable(load());

archiveSettings.subscribe(value => {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(normalizeArchiveSettings(value)));
  } catch {
    // localStorage unavailable (private mode, tests)
  }
});

// Human readable summary of the entries of a delete result that could not be deleted
// (e.g. the torrent file could not be archived). Empty when everything went well.
export function describeDeleteFailures(result) {
  const failed = Array.isArray(result?.failed) ? result.failed : [];
  if (failed.length === 0) return '';
  const reasons = [...new Set(failed.map(entry => String(entry?.error ?? t('Unknown error'))))];
  return t('{count} instance(s) were not deleted:\n{join}', {
    count: failed.length,
    join: reasons.join('\n'),
  });
}
