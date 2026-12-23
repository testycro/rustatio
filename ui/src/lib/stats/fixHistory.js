// Fixes applied from the Statistics page, kept 24 hours in this browser so they can be undone.
const STORAGE_KEY = 'rustatio-stats-fixes';
export const UNDO_HOURS = 24;
const UNDO_MS = UNDO_HOURS * 3600 * 1000;

const isSame = (a, b) => {
  if (typeof a === 'number' && typeof b === 'number') return Math.abs(a - b) < 1e-9;
  return (a ?? null) === (b ?? null);
};

/**
 * What a fix changes on a torrent: the settings sent and the ones they replace. `current` is the
 * configuration as the app gives it.
 */
export function recordChange(instance, current, sent) {
  if (!current) return null;
  const after = { ...sent };
  // The app draws the ratio really used again when the stop ratio changes
  if ('stop_at_ratio' in after) after.effective_stop_at_ratio = null;
  const before = Object.fromEntries(Object.keys(after).map(key => [key, current[key] ?? null]));
  return { id: String(instance.id), name: instance.name, before, after };
}

export function createEntry(label, changes, now = Date.now()) {
  return {
    id: `${now}-${Math.random().toString(36).slice(2, 8)}`,
    time: now,
    label,
    changes: changes.filter(Boolean),
  };
}

export function stillUndoable(entries, now = Date.now()) {
  return (Array.isArray(entries) ? entries : []).filter(
    entry => entry?.time > now - UNDO_MS && entry.time <= now + 60_000 && entry.changes?.length > 0
  );
}

/**
 * What undoing would do now, from the current configurations (id -> configuration). A setting
 * changed again since the fix keeps its new value: undoing must not erase a later change.
 */
export function planUndo(entry, configs) {
  const restores = [];
  let gone = 0;
  let kept = 0;
  for (const { id, name, before, after } of entry.changes) {
    const current = configs.get(id);
    if (!current) {
      gone += 1;
      continue;
    }
    const config = {};
    let changedSince = false;
    for (const key of Object.keys(after)) {
      if (isSame(before[key], after[key])) continue;
      if (isSame(current[key], after[key])) config[key] = before[key];
      // Never listed by itself: it only goes with the stop ratio
      else if (key !== 'effective_stop_at_ratio') changedSince = true;
    }
    if (!('stop_at_ratio' in config)) delete config.effective_stop_at_ratio;
    if (changedSince) kept += 1;
    if (Object.keys(config).length > 0) restores.push({ id, name, config });
  }
  return { restores, gone, kept };
}

export function loadHistory(storage = globalThis.localStorage) {
  try {
    return stillUndoable(JSON.parse(storage.getItem(STORAGE_KEY) ?? '[]'));
  } catch {
    return [];
  }
}

/** Saves the entries, the newest first; the oldest are dropped when the browser has no room. */
export function saveHistory(entries, storage = globalThis.localStorage) {
  let kept = stillUndoable(entries);
  for (;;) {
    try {
      storage.setItem(STORAGE_KEY, JSON.stringify(kept));
      return kept;
    } catch {
      if (kept.length === 0) return [];
      kept = kept.slice(0, -1);
    }
  }
}
