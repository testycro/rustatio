import { writable, derived, get } from 'svelte/store';
import { api, getRunMode } from '$lib/api';
import { normalizeViewMode } from '$lib/core/viewMode.js';
import { instanceActions } from '$lib/core/instanceStore.js';
import {
  applyAllGridFilters,
  applyBaseGridFilters,
  applySearchFilter,
  applyStateFilter,
  buildStateFilterEntries,
  buildTagFilterEntries,
  buildTrackerFilterEntries,
} from '$lib/grid/gridFilters.js';

const VIEW_MODE_KEY = 'rustatio-view-mode';

function loadViewMode() {
  try {
    return normalizeViewMode(localStorage.getItem(VIEW_MODE_KEY));
  } catch {
    return 'standard';
  }
}

export const viewMode = writable(loadViewMode());

viewMode.subscribe(mode => {
  try {
    localStorage.setItem(VIEW_MODE_KEY, normalizeViewMode(mode));
  } catch {
    // localStorage unavailable
  }
});

// All instance summaries from the server
export const gridInstances = writable([]);

// Selected instance IDs
export const selectedIds = writable(new Set());

// Filter/search state
export const gridFilters = writable({
  search: '',
  stateFilter: 'all',
  tagFilter: [],
  trackerFilter: [],
  tagSearch: '',
  trackerSearch: '',
});

export const stateFilterEntries = derived(
  [gridInstances, gridFilters],
  ([$instances, $filters]) => {
    const scoped = applyBaseGridFilters(applySearchFilter($instances, $filters), {
      ...$filters,
      stateFilter: 'all',
    });
    return buildStateFilterEntries(scoped);
  }
);

export const tagFilterEntries = derived([gridInstances, gridFilters], ([$instances, $filters]) => {
  const scoped = applyStateFilter(applySearchFilter($instances, $filters), $filters);
  return buildTagFilterEntries(scoped, $filters);
});

export const trackerFilterEntries = derived(
  [gridInstances, gridFilters],
  ([$instances, $filters]) => {
    const scoped = applyBaseGridFilters($instances, { ...$filters, trackerFilter: [] });
    return buildTrackerFilterEntries(scoped, $filters);
  }
);

// Sorting state
export const gridSort = writable({
  column: 'name',
  direction: 'asc',
});

// Filtered + sorted instances (derived)
export const filteredGridInstances = derived(
  [gridInstances, gridFilters, gridSort],
  ([$instances, $filters, $sort]) => {
    let result = applyAllGridFilters($instances, $filters);

    // Sort
    result = [...result].sort((a, b) => {
      const isProgress = $sort.column === 'progress';
      const sortKey = $sort.column;
      let aVal = isProgress ? (a.overallProgress ?? a.torrentCompletion) : a[sortKey];
      let bVal = isProgress ? (b.overallProgress ?? b.torrentCompletion) : b[sortKey];

      if (typeof aVal === 'string') {
        aVal = aVal.toLowerCase();
        bVal = (bVal || '').toLowerCase();
      }

      if (aVal < bVal) return $sort.direction === 'asc' ? -1 : 1;
      if (aVal > bVal) return $sort.direction === 'asc' ? 1 : -1;
      return 0;
    });

    return result;
  }
);

// Polling interval reference
let pollInterval = null;
let isFetching = false;

// Track IDs with an action in progress, by id (as text).
// Maps id -> { optimistic: state shown meanwhile, targets: states that end it, ts: Date.now() }
// The optimistic state is kept until the backend catches up or the TTL expires.
const PENDING_TTL_MS = 30000;
const pendingStateIds = new Map();

function reconcileSummary(summary) {
  const pending = pendingStateIds.get(String(summary.id));
  if (!pending) return summary;

  const caughtUp = pending.targets.includes(summary.state?.toLowerCase());
  if (caughtUp || Date.now() - pending.ts > PENDING_TTL_MS) {
    pendingStateIds.delete(String(summary.id));
    return summary;
  }

  // Still pending: keep the optimistic state
  return { ...summary, state: pending.optimistic };
}

const ACTIONS = {
  start: {
    from: ['stopped'],
    optimistic: 'starting',
    targets: ['running', 'idle', 'paused'],
    flags: { isRunning: true, isPaused: false },
    call: ids => api.gridStart(ids),
  },
  stop: {
    from: ['running', 'idle', 'paused', 'starting'],
    optimistic: 'stopping',
    targets: ['stopped'],
    flags: { isRunning: false, isPaused: false },
    call: ids => api.gridStop(ids),
  },
  pause: {
    from: ['running', 'idle'],
    optimistic: 'paused',
    targets: ['paused', 'stopped'],
    flags: { isRunning: true, isPaused: true },
    call: ids => api.gridPause(ids),
  },
  resume: {
    from: ['paused'],
    optimistic: 'running',
    targets: ['running', 'idle', 'stopped'],
    flags: { isRunning: true, isPaused: false },
    call: ids => api.gridResume(ids),
  },
};

/**
 * Runs an action on instances: the table shows the new state at once, then the backend is
 * called. When it refuses, the real state comes back.
 */
async function runAction(name, ids) {
  const { optimistic, targets, flags, call } = ACTIONS[name];
  const keys = new Set(ids.map(String));
  const ts = Date.now();
  for (const key of keys) pendingStateIds.set(key, { optimistic, targets, ts });
  gridInstances.update(list =>
    list.map(inst => (keys.has(String(inst.id)) ? { ...inst, state: optimistic } : inst))
  );

  const forget = id => {
    // Not when another action was asked meanwhile
    if (pendingStateIds.get(String(id))?.ts === ts) pendingStateIds.delete(String(id));
  };

  let result;
  try {
    result = await call(ids);
  } catch (error) {
    keys.forEach(forget);
    await gridActions.fetchSummaries();
    throw error;
  }
  const failed = new Set((result?.failed ?? []).map(entry => String(entry.id)));
  failed.forEach(forget);
  instanceActions.syncInstanceStates(
    ids.filter(id => !failed.has(String(id))),
    flags
  );
  await gridActions.fetchSummaries();
  return result;
}

/** Runs an action on the selected instances it makes sense for. */
async function runOnSelection(name) {
  const selected = get(selectedIds);
  const { from } = ACTIONS[name];
  const ids = get(gridInstances)
    .filter(inst => selected.has(inst.id) && from.includes(inst.state?.toLowerCase()))
    .map(inst => inst.id);
  if (ids.length === 0) return undefined;
  return runAction(name, ids);
}

// After grid import, fetch actual backend configs so the standard view shows
// the real per-instance rates (randomized from range) instead of default preset values.
async function syncImportedInstances(imported, importConfig = {}) {
  const importedIds = new Set(imported.map(inst => String(inst.id)));
  try {
    const serverInstances = await api.listInstances();
    if (serverInstances?.length > 0) {
      const matched = serverInstances.filter(inst => importedIds.has(String(inst.id)));
      instanceActions.mergeServerInstances(matched);
      for (const inst of matched) {
        importedIds.delete(String(inst.id));
      }
    }
  } catch {
    // listInstances may not return config (Tauri/WASM)
  }
  // Fallback for instances not found in listInstances — use the import config
  // so the standard view reflects the actual rates/client/settings from the import dialog
  const defaults = importConfig.baseConfig || {};
  if (importConfig.autoStart) defaults.autoStart = true;
  for (const id of importedIds) {
    const inst = imported.find(i => String(i.id) === id);
    await instanceActions.addInstanceToStore(id, inst?.name || '', defaults);
  }
}

export const gridActions = {
  fetchSummaries: async () => {
    if (isFetching) return;
    isFetching = true;
    try {
      // Desktop and server advance fakers in backend schedulers. WASM has no
      // scheduler, so its grid still advances running fakers before reading.
      if (getRunMode() === 'wasm') {
        const running = get(gridInstances).filter(i => i.state === 'running');
        await Promise.allSettled(running.map(i => api.updateStatsOnly(i.id)));
      }
      const summaries = await api.listSummaries();
      if (!summaries) return;

      // Reconcile pending optimistic states with backend reality
      gridInstances.set(summaries.map(reconcileSummary));
    } catch (error) {
      console.error('Failed to fetch summaries:', error);
    } finally {
      isFetching = false;
    }
  },

  // Apply pushed summaries (SSE) to the grid without an extra fetch.
  applySummaries: (summaries = []) => {
    const current = get(gridInstances);
    if (current.length === 0 || !Array.isArray(summaries) || summaries.length === 0) return;

    const byId = new Map(
      summaries.filter(s => s && s.id != null).map(s => [String(s.id), reconcileSummary(s)])
    );
    if (byId.size === 0) return;

    let matched = false;
    const next = current.map(inst => {
      const summary = byId.get(String(inst.id));
      if (!summary) return inst;
      matched = true;
      return { ...inst, ...summary };
    });

    if (matched) gridInstances.set(next);
  },

  startPolling: (intervalMs = 1000) => {
    gridActions.stopPolling();
    gridActions.fetchSummaries();
    pollInterval = setInterval(() => gridActions.fetchSummaries(), intervalMs);
  },

  stopPolling: () => {
    if (pollInterval) {
      clearInterval(pollInterval);
      pollInterval = null;
    }
  },

  selectAll: () => {
    const all = get(filteredGridInstances);
    selectedIds.set(new Set(all.map(i => i.id)));
  },

  deselectAll: () => {
    selectedIds.set(new Set());
  },

  getSelectedIds: () => {
    return [...get(selectedIds)];
  },

  toggleSort: column => {
    gridSort.update(s => {
      if (s.column === column) {
        return { column, direction: s.direction === 'asc' ? 'desc' : 'asc' };
      }
      return { column, direction: 'asc' };
    });
  },

  gridStart: () => runOnSelection('start'),
  gridStop: () => runOnSelection('stop'),
  gridPause: () => runOnSelection('pause'),
  gridResume: () => runOnSelection('resume'),

  // Same actions on given instances (buttons of the sidebar)
  pauseMany: ids => runAction('pause', ids),
  resumeMany: ids => runAction('resume', ids),
  startMany: ids => runAction('start', ids),
  stopMany: ids => runAction('stop', ids),

  gridDelete: async (archiveDir = null) => {
    const ids = gridActions.getSelectedIds();
    if (ids.length === 0) return;
    const result = await api.gridDelete(ids, archiveDir);
    // Instances whose torrent file could not be archived are kept
    const kept = new Set((result?.failed ?? []).map(entry => String(entry.id)));
    const deleted = ids.filter(id => !kept.has(String(id)));
    selectedIds.update(s => {
      const next = new Set(s);
      for (const id of deleted) next.delete(id);
      return next;
    });
    for (const id of deleted) {
      instanceActions.removeInstanceFromStore(id);
    }
    await gridActions.fetchSummaries();
    return result;
  },

  gridTag: async (addTags, removeTags) => {
    const ids = gridActions.getSelectedIds();
    if (ids.length === 0) return;
    const result = await api.gridTag(ids, addTags, removeTags);
    await gridActions.fetchSummaries();
    return result;
  },

  import: async (files, config = {}) => {
    const result = await api.gridImport(files, config);
    if (result?.imported?.length > 0) {
      await syncImportedInstances(result.imported, config);
    }
    await gridActions.fetchSummaries();
    return result;
  },

  importFolder: async (path, config = {}) => {
    const result = await api.gridImportFolder(path, config);
    if (result?.imported?.length > 0) {
      await syncImportedInstances(result.imported, config);
    }
    await gridActions.fetchSummaries();
    return result;
  },

  // Single-instance actions (used by context menu)
  startInstance: id => runAction('start', [id]),
  stopInstance: id => runAction('stop', [id]),
  pauseInstance: id => runAction('pause', [id]),
  resumeInstance: id => runAction('resume', [id]),

  deleteInstance: async (id, archiveDir = null) => {
    const result = await api.gridDelete([id], archiveDir);
    if ((result?.failed ?? []).some(entry => String(entry.id) === String(id))) {
      await gridActions.fetchSummaries();
      return result;
    }
    selectedIds.update(s => {
      const next = new Set(s);
      next.delete(id);
      return next;
    });
    instanceActions.removeInstanceFromStore(id);
    await gridActions.fetchSummaries();
    return result;
  },

  selectByState: state => {
    const all = get(filteredGridInstances);
    const matching = all.filter(i => i.state?.toLowerCase() === state);
    selectedIds.set(new Set(matching.map(i => i.id)));
  },

  selectByTag: tag => {
    const all = get(filteredGridInstances);
    const matching = all.filter(i => i.tags?.includes(tag));
    selectedIds.set(new Set(matching.map(i => i.id)));
  },

  invertSelection: () => {
    const all = get(filteredGridInstances);
    const current = get(selectedIds);
    const inverted = new Set();
    for (const inst of all) {
      if (!current.has(inst.id)) inverted.add(inst.id);
    }
    selectedIds.set(inverted);
  },
};
