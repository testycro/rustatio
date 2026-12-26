<script>
  import { t } from '$lib/i18n/index.js';
  import { onDestroy, onMount } from 'svelte';
  import { api, getRunMode } from '$lib/api.js';
  import { instanceActions } from '$lib/core/instanceStore.js';
  import {
    DEFAULT_PRESET_CHANGED_EVENT,
    getDefaultPreset,
    refreshDefaultPreset,
  } from '$lib/presets/defaultPreset.js';
  import { watchFocusQuery } from '$lib/watch/watchViewState.js';
  import {
    buildWatchTree,
    collectFolderIds,
    filterWatchFiles,
    flattenTree,
    folderId,
    isWithinPath,
    normalizePath,
  } from '$lib/watch/watchTree.js';
  import { findDuplicateFiles } from '$lib/watch/watchDuplicates.js';
  import { formatBytes } from '$lib/core/format.js';
  import { cn } from '$lib/core/utils.js';
  import Button from '$lib/components/ui/button.svelte';
  import ConfirmDialog from '../common/ConfirmDialog.svelte';
  import ArchiveOption from '../common/ArchiveOption.svelte';
  import { archiveSettings } from '$lib/core/archiveSettings.js';
  import { archiveIncomplete, currentArchiveDir } from '$lib/core/archiveDir.js';
  import {
    ChevronRight,
    Folder,
    FolderOpen,
    File,
    CheckCircle2,
    Clock3,
    AlertTriangle,
    RefreshCw,
    RotateCw,
    Trash2,
    Search,
    HardDrive,
    FolderUp,
    X,
  } from '@lucide/svelte';

  const isTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

  let watchStatus = $state(null);
  let watchConfig = $state({ max_depth: 1, auto_start: false, watch_dir: '' });
  let watchDefaultPresetName = $state(t('Rustatio++ defaults'));
  let watchFiles = $state([]);
  let isLoading = $state(false);
  let isReloading = $state(false);
  let reloadingFile = $state(null);
  let deletingFile = $state(null);
  let deletingFolder = $state(null);
  let pickingFolder = $state(false);
  let saveConfigBusy = $state(false);
  let error = $state('');
  let searchQuery = $state('');
  let statusFilter = $state('all');
  let expandedIds = $state(new Set());
  let isEmptyExpanded = $state(true);
  let lastWatchKey = $state('');
  let isWatchMode = $derived(getRunMode() === 'server' || getRunMode() === 'desktop');
  let pendingFocusQuery = $state('');
  let focusAppliedAt = 0;
  let actionConfirmVisible = $state(false);
  let actionConfirmTitle = $state(t('Confirm Action'));
  let actionConfirmMessage = $state('');
  let actionConfirmOkLabel = $state(t('Confirm'));
  let actionConfirmCancelLabel = $state(t('Cancel'));
  let actionConfirmKind = $state('info');
  let actionConfirmShowArchive = $state(false);
  let actionConfirmResolve = null;
  let isLoadingGuard = false;
  let pollInterval = null;
  let removeDefaultPresetListener = null;
  let selectedPaths = $state(new Set());
  let deletingSelected = $state(false);
  let reloadingSelected = $state(false);
  let lastSelectedPath = $state('');

  const statusTabs = [
    { key: 'all', label: t('All') },
    { key: 'pending', label: t('Pending') },
    { key: 'loaded', label: t('Loaded') },
    { key: 'invalid', label: t('Invalid') },
  ];

  function getStatusBadge(status) {
    switch (status) {
      case 'loaded':
        return 'bg-stat-upload/20 text-stat-upload border-stat-upload/30';
      case 'pending':
        return 'bg-stat-ratio/20 text-stat-ratio border-stat-ratio/30';
      case 'invalid':
        return 'bg-stat-leecher/20 text-stat-leecher border-stat-leecher/30';
      default:
        return 'bg-muted/70 text-muted-foreground border-border';
    }
  }

  function getStatusIcon(status) {
    if (status === 'loaded') return CheckCircle2;
    if (status === 'pending') return Clock3;
    if (status === 'invalid') return AlertTriangle;
    return File;
  }

  function buildWatchKey(files = []) {
    return files
      .map(file => `${normalizePath(file?.filename)}:${file?.status || ''}`)
      .sort()
      .join('|');
  }

  function trimPath(path) {
    return String(path || '')
      .replace(/\\/g, '/')
      .replace(/\/+/g, '/')
      .trim();
  }

  function folderFiles(folderPath) {
    return watchFiles.filter(file => {
      const name = normalizePath(file?.filename);
      return isWithinPath(name, folderPath);
    });
  }

  function askActionConfirm({
    title,
    message,
    okLabel = t('Confirm'),
    cancelLabel = t('Cancel'),
    kind = 'info',
    showArchive = false,
  }) {
    actionConfirmTitle = title;
    actionConfirmMessage = message;
    actionConfirmOkLabel = okLabel;
    actionConfirmCancelLabel = cancelLabel;
    actionConfirmKind = kind;
    actionConfirmShowArchive = showArchive;
    actionConfirmVisible = true;
    return new Promise(resolve => {
      actionConfirmResolve = resolve;
    });
  }

  function resolveActionConfirm(result) {
    actionConfirmVisible = false;
    const resolve = actionConfirmResolve;
    actionConfirmResolve = null;
    if (resolve) {
      resolve(result);
    }
  }

  function indeterminate(node, value) {
    node.indeterminate = Boolean(value);
    return {
      update(next) {
        node.indeterminate = Boolean(next);
      },
    };
  }

  async function confirmFolderDelete(folderPath, count) {
    return askActionConfirm({
      title: t('Delete Folder Files'),
      message: t('Delete {count} torrent file(s) in "{value}"?', {
        count,
        value: folderPath || 'Root',
      }),
      okLabel: t('Delete All'),
      cancelLabel: t('Cancel'),
      kind: 'warning',
      showArchive: true,
    });
  }

  async function confirmSelectedDelete(count) {
    return askActionConfirm({
      title: t('Delete Selected Files'),
      message: t('Delete {count} selected torrent file(s)?', { count }),
      okLabel: t('Delete Selected'),
      cancelLabel: t('Cancel'),
      kind: 'warning',
      showArchive: true,
    });
  }

  async function confirmFileDelete(filename) {
    return askActionConfirm({
      title: t('Delete File'),
      message: t('Delete "{filename}"?', { filename }),
      okLabel: t('Delete'),
      cancelLabel: t('Cancel'),
      kind: 'warning',
      showArchive: true,
    });
  }

  async function loadWatchData() {
    if (!isWatchMode) return;
    if (isLoadingGuard) return;

    isLoadingGuard = true;
    isLoading = true;
    error = '';

    try {
      const timeout = new Promise((_, reject) => {
        setTimeout(() => reject(new Error(t('Watch folder request timed out'))), 10000);
      });

      const [status, files, config] = await Promise.race([
        Promise.all([api.getWatchStatus(), api.listWatchFiles(), api.getWatchConfig()]),
        timeout,
      ]);

      watchStatus = status;
      watchFiles = files || [];
      watchConfig = {
        max_depth: Number(config?.max_depth ?? 1),
        auto_start: Boolean(config?.auto_start),
        watch_dir: String(config?.watch_dir || status?.watch_dir || ''),
      };

      await refreshDefaultPreset();
      watchDefaultPresetName = getDefaultPreset()?.name || t('Rustatio++ defaults');

      const nextKey = buildWatchKey(watchFiles);
      const needsReset = nextKey !== lastWatchKey;
      lastWatchKey = nextKey;

      if (needsReset && isEmptyExpanded) {
        expandedIds = collectFolderIds(buildWatchTree(watchFiles));
        isEmptyExpanded = expandedIds.size === 0;
      }
    } catch (e) {
      console.error('Failed to load watch folder data:', e);
      error = e.message;
    } finally {
      isLoading = false;
      isLoadingGuard = false;
    }
  }

  async function saveWatchConfig(partial) {
    const merged = {
      max_depth: Number(partial?.max_depth ?? watchConfig.max_depth ?? 1),
      auto_start: Boolean(partial?.auto_start ?? watchConfig.auto_start),
      watch_dir: trimPath(partial?.watch_dir ?? watchConfig.watch_dir ?? ''),
    };

    if (!Number.isFinite(merged.max_depth) || merged.max_depth < 0) {
      error = t('Max depth must be 0 or greater');
      return false;
    }

    saveConfigBusy = true;
    error = '';
    try {
      await api.setWatchConfig({
        max_depth: Math.floor(merged.max_depth),
        auto_start: merged.auto_start,
        watch_dir: merged.watch_dir,
      });
      watchConfig = { ...merged, max_depth: Math.floor(merged.max_depth) };
      await loadWatchData();
      return true;
    } catch (e) {
      console.error('Failed to save watch config:', e);
      error = e.message || t('Failed to save watch config');
      return false;
    } finally {
      saveConfigBusy = false;
    }
  }

  async function handleWatchDirCommit() {
    await saveWatchConfig({ watch_dir: watchConfig.watch_dir });
  }

  async function handleMaxDepthCommit() {
    await saveWatchConfig({ max_depth: watchConfig.max_depth });
  }

  async function handleAutoStartChange(event) {
    if (saveConfigBusy) {
      if (event?.target) {
        event.target.checked = Boolean(watchConfig.auto_start);
      }
      return;
    }

    const previous = Boolean(watchConfig.auto_start);
    const next = Boolean(event?.target?.checked);

    if (next === previous) return;

    let summaries;
    try {
      summaries = await api.listSummaries();
    } catch (e) {
      console.error('Failed to list summaries for auto-start prompt:', e);
      error = e.message || t('Failed to load watch-folder instances');
      watchConfig.auto_start = previous;
      if (event?.target) {
        event.target.checked = previous;
      }
      return;
    }

    const watchInstances = (summaries || []).filter(s => s.source === 'watch_folder');
    const targets = watchInstances.map(s => String(s.id)).filter(id => id.length > 0);

    if (next) {
      if (targets.length > 0) {
        const ask = await askActionConfirm({
          title: t('Start Watch Torrents Now'),
          message: t('Auto-start is enabled. Start {count} watch-folder torrent(s) now?', {
            count: targets.length,
          }),
          okLabel: t('Start Now'),
          cancelLabel: t('Later'),
          kind: 'info',
        });

        if (ask) {
          await api.gridStart(targets);
          await instanceActions.reconcileWithBackend();
          await loadWatchData();
        }
      }

      watchConfig.auto_start = next;
      const saved = await saveWatchConfig({ auto_start: next });
      if (!saved) {
        watchConfig.auto_start = previous;
      }
      return;
    }

    const runningTargets = watchInstances
      .filter(s =>
        ['running', 'starting', 'paused', 'idle'].includes(String(s.state || '').toLowerCase())
      )
      .map(s => String(s.id))
      .filter(id => id.length > 0);

    if (runningTargets.length === 0) {
      watchConfig.auto_start = next;
      const saved = await saveWatchConfig({ auto_start: next });
      if (!saved) {
        watchConfig.auto_start = previous;
        if (event?.target) {
          event.target.checked = previous;
        }
      }
      return;
    }

    const askStop = await askActionConfirm({
      title: t('Stop Watch Torrents Now'),
      message: t('Auto-start is disabled. Stop {count} watch-folder torrent(s) now?', {
        count: runningTargets.length,
      }),
      okLabel: t('Stop Now'),
      cancelLabel: t('Keep Running'),
      kind: 'warning',
    });

    if (askStop) {
      await api.gridStop(runningTargets);
      await instanceActions.reconcileWithBackend();
      await loadWatchData();
    }

    watchConfig.auto_start = next;
    const saved = await saveWatchConfig({ auto_start: next });
    if (!saved) {
      watchConfig.auto_start = previous;
      if (event?.target) {
        event.target.checked = previous;
      }
    }
  }

  async function pickWatchDirectory() {
    if (!isTauri) return;
    pickingFolder = true;
    error = '';
    try {
      const dialog = await import('@tauri-apps/plugin-dialog');
      const selected = await dialog.open({
        directory: true,
        multiple: false,
        defaultPath: watchConfig.watch_dir || undefined,
      });
      if (!selected) return;

      const value = Array.isArray(selected) ? selected[0] : selected;
      if (!value) return;

      await saveWatchConfig({ watch_dir: String(value) });
    } catch (e) {
      console.error('Failed to pick watch directory:', e);
      error = e.message || t('Failed to pick watch directory');
    } finally {
      pickingFolder = false;
    }
  }

  async function handleDeleteFile(filename) {
    const confirmed = await confirmFileDelete(filename);
    if (!confirmed) return;
    const archiveDir = currentArchiveDir();

    deletingFile = filename;
    error = '';
    try {
      await api.deleteWatchFile(filename, archiveDir);
      const next = new Set(selectedPaths);
      next.delete(String(filename));
      selectedPaths = next;
      if (lastSelectedPath === String(filename)) {
        lastSelectedPath = '';
      }
      await instanceActions.reconcileWithBackend();
      await loadWatchData();
    } catch (e) {
      console.error('Failed to delete file:', e);
      error = e.message;
    } finally {
      deletingFile = null;
    }
  }

  async function handleDeleteSelected() {
    const targets = Array.from(selectedPaths);
    if (targets.length === 0) return;

    const confirmed = await confirmSelectedDelete(targets.length);
    if (!confirmed) return;

    const archiveDir = currentArchiveDir();
    deletingSelected = true;
    error = '';
    try {
      const jobs = targets.map(path => api.deleteWatchFile(path, archiveDir));
      await Promise.all(jobs);
      selectedPaths = new Set();
      lastSelectedPath = '';
      await instanceActions.reconcileWithBackend();
      await loadWatchData();
    } catch (e) {
      console.error('Failed to delete selected files:', e);
      error = e.message || t('Failed to delete selected files');
    } finally {
      deletingSelected = false;
    }
  }

  async function handleReloadSelected() {
    const targets = Array.from(selectedPaths);
    if (targets.length === 0) return;

    reloadingSelected = true;
    error = '';
    try {
      const jobs = targets.map(path => api.reloadWatchFile(path));
      const results = await Promise.allSettled(jobs);
      const failed = results.filter(result => result.status === 'rejected');

      if (failed.length > 0) {
        const reason = failed[0]?.reason;
        const detail = reason?.message || String(reason || t('Unknown error'));
        if (failed.length === targets.length) {
          error = t('Failed to reload selected files: {detail}', { detail });
        } else {
          const okCount = targets.length - failed.length;
          error = t('Reloaded {okCount}/{count} selected file(s). {count2} failed: {detail}', {
            okCount,
            count: targets.length,
            count2: failed.length,
            detail,
          });
        }
      }

      await instanceActions.reconcileWithBackend();
      await loadWatchData();
    } catch (e) {
      console.error('Failed to reload selected files:', e);
      error = e.message || t('Failed to reload selected files');
    } finally {
      reloadingSelected = false;
    }
  }

  function toggleFileSelected(path, checked, shiftKey = false) {
    const key = String(path || '');
    if (!key) return;

    const shouldSelect = checked ?? !selectedPaths.has(key);

    if (shiftKey && lastSelectedPath && lastSelectedPath !== key) {
      const start = visibleFilePaths.indexOf(lastSelectedPath);
      const end = visibleFilePaths.indexOf(key);
      if (start !== -1 && end !== -1) {
        const from = Math.min(start, end);
        const to = Math.max(start, end);
        const next = new Set(selectedPaths);
        for (let i = from; i <= to; i += 1) {
          const rangePath = visibleFilePaths[i];
          if (shouldSelect) {
            next.add(rangePath);
          } else {
            next.delete(rangePath);
          }
        }
        selectedPaths = next;
        lastSelectedPath = key;
        return;
      }
    }

    const next = new Set(selectedPaths);
    if (shouldSelect) {
      next.add(key);
    } else {
      next.delete(key);
    }
    selectedPaths = next;
    lastSelectedPath = key;
  }

  function toggleVisibleSelection(checked) {
    const shouldSelect = Boolean(checked);
    const next = new Set(selectedPaths);
    for (const path of visibleFilePaths) {
      if (shouldSelect) {
        next.add(path);
      } else {
        next.delete(path);
      }
    }
    selectedPaths = next;
  }

  function clearSelection() {
    selectedPaths = new Set();
    lastSelectedPath = '';
  }

  function toggleFolderSelection(folderPath, checked) {
    const info = folderSelectionState.get(folderPath);
    if (!info || info.total === 0) return;

    const next = new Set(selectedPaths);
    for (const path of info.paths) {
      if (checked) {
        next.add(path);
      } else {
        next.delete(path);
      }
    }
    selectedPaths = next;
  }

  function isInteractiveTarget(target) {
    if (!(target instanceof Element)) return false;
    return Boolean(target.closest('button, input, select, textarea, a, label'));
  }

  function handleFileRowClick(event, path) {
    if (isInteractiveTarget(event.target)) return;
    toggleFileSelected(path, undefined, Boolean(event.shiftKey));
  }

  function handleFileRowKeydown(event, path) {
    if (event.target !== event.currentTarget) return;
    if (event.key !== 'Enter' && event.key !== ' ') return;
    event.preventDefault();
    toggleFileSelected(path, undefined, Boolean(event.shiftKey));
  }

  async function handleDeleteFolder(folderPath) {
    const currentFiles = folderFiles(folderPath);
    if (currentFiles.length === 0) return;

    const confirmed = await confirmFolderDelete(folderPath, currentFiles.length);
    if (!confirmed) return;

    const files = folderFiles(folderPath);
    if (files.length === 0) return;

    const archiveDir = currentArchiveDir();
    deletingFolder = folderPath || '/';
    error = '';
    try {
      const jobs = files.map(file => api.deleteWatchFile(file.filename, archiveDir));
      await Promise.all(jobs);
      await instanceActions.reconcileWithBackend();
      await loadWatchData();
    } catch (e) {
      console.error('Failed to delete folder files:', e);
      error = e.message || t('Failed to delete folder files');
    } finally {
      deletingFolder = null;
    }
  }

  async function handleReloadFile(filename) {
    reloadingFile = filename;
    try {
      await api.reloadWatchFile(filename);
      await instanceActions.reconcileWithBackend();
      await loadWatchData();
    } catch (e) {
      console.error('Failed to reload file:', e);
      error = e.message;
    } finally {
      reloadingFile = null;
    }
  }

  async function handleReloadAll() {
    isReloading = true;
    error = '';
    try {
      await api.reloadAllWatchFiles();
      await instanceActions.reconcileWithBackend();
      await loadWatchData();
    } catch (e) {
      console.error('Failed to reload all files:', e);
      error = e.message;
    } finally {
      isReloading = false;
    }
  }

  function toggleFolder(path) {
    const id = folderId(path);
    const next = new Set(expandedIds);
    if (next.has(id)) {
      next.delete(id);
    } else {
      next.add(id);
    }
    expandedIds = next;
    isEmptyExpanded = expandedIds.size === 0;
  }

  function expandAll() {
    expandedIds = collectFolderIds(buildWatchTree(filteredFiles));
    isEmptyExpanded = expandedIds.size === 0;
  }

  function collapseAll() {
    expandedIds = new Set([folderId('')]);
    isEmptyExpanded = expandedIds.size === 0;
  }

  let filteredFiles = $derived.by(() => filterWatchFiles(watchFiles, searchQuery, statusFilter));
  let watchTree = $derived.by(() => buildWatchTree(filteredFiles));
  let watchRows = $derived.by(() => flattenTree(watchTree, expandedIds));
  let displayRows = $derived.by(() =>
    watchRows.filter(row => !(row.type === 'folder' && row.path === ''))
  );
  let folderCount = $derived.by(() => Math.max(0, collectFolderIds(watchTree).size - 1));
  let fileCount = $derived.by(() => filteredFiles.length);
  let loadedCount = $derived.by(
    () => watchFiles.filter(file => String(file?.status || '').toLowerCase() === 'loaded').length
  );
  let pendingCount = $derived.by(
    () => watchFiles.filter(file => String(file?.status || '').toLowerCase() === 'pending').length
  );
  let invalidCount = $derived.by(
    () => watchFiles.filter(file => String(file?.status || '').toLowerCase() === 'invalid').length
  );
  let totalOnDiskCount = $derived.by(() => watchFiles.length);
  let duplicateFiles = $derived(findDuplicateFiles(watchFiles));
  let visibleFilePaths = $derived.by(() =>
    displayRows.filter(row => row.type === 'file').map(row => String(row.path))
  );
  let selectedCount = $derived.by(() => selectedPaths.size);
  let allVisibleSelected = $derived.by(
    () => visibleFilePaths.length > 0 && visibleFilePaths.every(path => selectedPaths.has(path))
  );
  let someVisibleSelected = $derived.by(
    () => visibleFilePaths.some(path => selectedPaths.has(path)) && !allVisibleSelected
  );
  let folderSelectionState = $derived.by(() => {
    const state = new Map();

    for (const row of displayRows) {
      if (row.type !== 'folder') continue;

      const paths = visibleFilePaths.filter(path => isWithinPath(path, row.path));
      let selected = 0;
      for (const path of paths) {
        if (selectedPaths.has(path)) selected += 1;
      }

      const total = paths.length;
      const all = total > 0 && selected === total;
      const some = selected > 0 && !all;
      state.set(row.path, { paths, total, all, some });
    }

    return state;
  });
  let filteredMap = $derived.by(() => {
    const map = new Map();
    for (const file of filteredFiles) {
      map.set(file.filename, file);
    }
    return map;
  });

  function isSameSet(a, b) {
    if (a.size !== b.size) return false;
    for (const value of a) {
      if (!b.has(value)) return false;
    }
    return true;
  }

  $effect(() => {
    const safeExpanded = new Set();
    for (const id of expandedIds) {
      if (id === folderId('')) {
        safeExpanded.add(id);
        continue;
      }
      const path = id.replace('folder:', '');
      const exists = filteredFiles.some(file => isWithinPath(file.filename, path));
      if (exists) safeExpanded.add(id);
    }
    if (safeExpanded.size === 0) {
      safeExpanded.add(folderId(''));
    }
    if (!isSameSet(safeExpanded, expandedIds)) {
      expandedIds = safeExpanded;
      isEmptyExpanded = expandedIds.size === 0;
    }
  });

  $effect(() => {
    const available = new Set(visibleFilePaths);
    const next = new Set();
    for (const path of selectedPaths) {
      if (available.has(path)) {
        next.add(path);
      }
    }
    if (!isSameSet(next, selectedPaths)) {
      selectedPaths = next;
    }

    if (lastSelectedPath && !available.has(lastSelectedPath)) {
      lastSelectedPath = '';
    }
  });

  onMount(() => {
    const syncDefaultPresetName = async () => {
      await refreshDefaultPreset();
      watchDefaultPresetName = getDefaultPreset()?.name || t('Rustatio++ defaults');
    };

    syncDefaultPresetName();
    window.addEventListener(DEFAULT_PRESET_CHANGED_EVENT, syncDefaultPresetName);
    removeDefaultPresetListener = () => {
      window.removeEventListener(DEFAULT_PRESET_CHANGED_EVENT, syncDefaultPresetName);
    };

    if (!isWatchMode) return;
    loadWatchData();
    pollInterval = setInterval(loadWatchData, 15000);
  });

  $effect(() => {
    const query = $watchFocusQuery;
    if (!query) return;
    pendingFocusQuery = String(query);
    watchFocusQuery.set('');
  });

  $effect(() => {
    if (!pendingFocusQuery) return;
    if (isLoading) return;

    const now = Date.now();
    // Prevent rapid duplicate applications during re-renders
    if (now - focusAppliedAt < 100) return;
    focusAppliedAt = now;

    searchQuery = pendingFocusQuery;
    statusFilter = 'all';
    expandAll();
    pendingFocusQuery = '';
  });

  onDestroy(() => {
    if (actionConfirmResolve) {
      resolveActionConfirm(false);
    }

    if (removeDefaultPresetListener) {
      removeDefaultPresetListener();
      removeDefaultPresetListener = null;
    }

    isLoadingGuard = false;
    if (pollInterval) {
      clearInterval(pollInterval);
      pollInterval = null;
    }
  });
</script>

<div class="flex flex-col gap-2 h-full w-full max-w-none">
  <div class="border border-border bg-card">
    <div
      class="flex min-h-9 flex-wrap items-center justify-between gap-2 border-b border-border px-2.5 py-1"
    >
      <div class="flex min-w-0 items-center gap-2">
        <HardDrive size={13} class="text-muted-foreground" />
        <span
          class="truncate text-[0.625rem] font-semibold uppercase tracking-[0.16em] text-muted-foreground"
        >
          {t('Watch explorer')}
        </span>
      </div>
      <div class="flex items-center gap-2 flex-wrap justify-end">
        <div class="hidden lg:flex items-center gap-1.5">
          <span
            class="inline-flex items-center gap-1 rounded-md border border-primary/30 bg-primary/10 px-2 py-0.5 text-[0.625rem] font-medium text-primary"
            title={t('Unique torrents with a loaded instance — duplicate files share one instance')}
          >
            {t('Instances')} <span class="font-semibold">{watchStatus?.loaded_count ?? 0}</span>
          </span>
          <span
            class="inline-flex items-center gap-1 rounded-md border border-stat-upload/30 bg-stat-upload/10 px-2 py-0.5 text-[0.625rem] font-medium text-stat-upload"
            title={t('Loaded files (duplicate files share their instance)')}
          >
            {t('Loaded')} <span class="font-semibold">{loadedCount}</span>
          </span>
          <span
            class="inline-flex items-center gap-1 rounded-md border border-stat-ratio/30 bg-stat-ratio/10 px-2 py-0.5 text-[0.625rem] font-medium text-stat-ratio"
            title={t('Pending files')}
          >
            {t('Pending')} <span class="font-semibold">{pendingCount}</span>
          </span>
          <span
            class="inline-flex items-center gap-1 rounded-md border border-stat-leecher/30 bg-stat-leecher/10 px-2 py-0.5 text-[0.625rem] font-medium text-stat-leecher"
            title={t('Invalid files')}
          >
            {t('Invalid')} <span class="font-semibold">{invalidCount}</span>
          </span>
          <span
            class="inline-flex items-center gap-1 rounded-md border border-border bg-muted/30 px-2 py-0.5 text-[0.625rem] font-medium text-muted-foreground"
            title={t('Total files on disk')}
          >
            {t('Total')} <span class="font-semibold text-foreground">{totalOnDiskCount}</span>
          </span>
        </div>
        <Button
          onclick={loadWatchData}
          disabled={isLoading ||
            isReloading ||
            reloadingSelected ||
            deletingSelected ||
            Boolean(reloadingFile) ||
            Boolean(deletingFile) ||
            Boolean(deletingFolder) ||
            saveConfigBusy}
          size="sm"
          variant="outline"
          class="gap-1.5"
        >
          {#snippet children()}
            <RefreshCw size={12} class={cn(isLoading && 'animate-spin')} />
            {isLoading ? t('Loading') : t('Refresh')}
          {/snippet}
        </Button>
        <Button
          onclick={handleReloadAll}
          disabled={isLoading ||
            isReloading ||
            reloadingSelected ||
            deletingSelected ||
            Boolean(reloadingFile) ||
            Boolean(deletingFile) ||
            Boolean(deletingFolder) ||
            saveConfigBusy}
          size="sm"
          variant="outline"
          class="gap-1.5"
        >
          {#snippet children()}
            <RotateCw size={12} class={cn(isReloading && 'animate-spin')} />
            {isReloading ? t('Reloading') : t('Reload All')}
          {/snippet}
        </Button>
        <Button
          onclick={handleReloadSelected}
          disabled={selectedCount === 0 ||
            reloadingSelected ||
            deletingSelected ||
            isLoading ||
            isReloading ||
            Boolean(reloadingFile) ||
            Boolean(deletingFile) ||
            Boolean(deletingFolder) ||
            saveConfigBusy}
          size="sm"
          variant="outline"
          class="gap-1.5"
          title={t('Reload selected files')}
        >
          {#snippet children()}
            {#if reloadingSelected}
              <RotateCw size={12} class="animate-spin" />
              {t('Reloading ({selectedCount})', { selectedCount })}
            {:else}
              <RotateCw size={12} />
              {t('Reload Selected ({selectedCount})', { selectedCount })}
            {/if}
          {/snippet}
        </Button>
        <Button
          onclick={handleDeleteSelected}
          disabled={selectedCount === 0 ||
            deletingSelected ||
            reloadingSelected ||
            isLoading ||
            isReloading ||
            Boolean(reloadingFile) ||
            Boolean(deletingFile) ||
            Boolean(deletingFolder) ||
            saveConfigBusy}
          size="sm"
          variant="outline"
          class="gap-1.5 text-stat-leecher border-stat-leecher/40 hover:bg-stat-leecher/10"
          title={t('Delete selected files')}
        >
          {#snippet children()}
            {#if deletingSelected}
              <RotateCw size={12} class="animate-spin" />
              {t('Deleting ({selectedCount})', { selectedCount })}
            {:else}
              <Trash2 size={12} />
              {t('Delete Selected ({selectedCount})', { selectedCount })}
            {/if}
          {/snippet}
        </Button>
        <Button
          onclick={clearSelection}
          disabled={selectedCount === 0 || deletingSelected || reloadingSelected}
          size="sm"
          variant="outline"
          class="gap-1"
          title={t('Clear selected files')}
        >
          {#snippet children()}
            <X size={12} />
            {t('Clear')}
          {/snippet}
        </Button>
        <div class="text-[0.625rem] text-muted-foreground hidden xl:block">
          {t('Visible selection only')}
        </div>
      </div>
    </div>

    {#if !isWatchMode}
      <div class="p-3 text-xs text-muted-foreground">
        {t('Watch folder is available in server and desktop modes.')}
      </div>
    {:else}
      <div class="grid w-full grid-cols-1 gap-2 p-2.5 xl:grid-cols-[300px_minmax(0,1fr)]">
        <section class="space-y-2">
          <div class="space-y-1.5 border border-border bg-background p-2">
            <div class="text-[0.625rem] uppercase tracking-wider text-muted-foreground">
              {t('Watch directory')}
            </div>
            <div class="flex items-start gap-2">
              <input
                bind:value={watchConfig.watch_dir}
                onchange={handleWatchDirCommit}
                onkeydown={event => event.key === 'Enter' && event.currentTarget.blur()}
                class="h-8 flex-1 border border-input bg-background px-2.5 text-xs text-foreground"
                placeholder={t('/path/to/watch')}
                disabled={saveConfigBusy}
              />
              {#if isTauri}
                <Button
                  onclick={pickWatchDirectory}
                  size="icon"
                  variant="outline"
                  disabled={pickingFolder || saveConfigBusy}
                  title={t('Choose folder')}
                >
                  {#snippet children()}
                    <FolderUp size={14} class={cn(pickingFolder && 'opacity-60')} />
                  {/snippet}
                </Button>
              {/if}
            </div>
            <div class="flex items-center gap-2">
              <label class="text-[0.6875rem] text-muted-foreground" for="watchDepth">
                {t('Max depth')}
              </label>
              <input
                id="watchDepth"
                type="number"
                min="0"
                step="1"
                class="h-7 w-16 border border-input bg-background px-2 text-xs tabular-nums text-foreground"
                bind:value={watchConfig.max_depth}
                onchange={handleMaxDepthCommit}
                disabled={saveConfigBusy}
              />
            </div>
            <div class="text-[0.625rem] text-muted-foreground/80 leading-tight">
              {t('Use')} <strong>0</strong>
              {t('for unlimited depth.')}
            </div>
            <label
              class="flex items-start gap-2 text-[0.6875rem] leading-tight text-muted-foreground cursor-pointer"
            >
              <input
                type="checkbox"
                class="mt-0.5"
                checked={watchConfig.auto_start}
                onchange={handleAutoStartChange}
                disabled={saveConfigBusy}
              />
              <span>
                {t('Auto start on application startup and torrent load')}
                <span class="block text-[0.6875rem] text-muted-foreground/80">
                  {t('Watch-folder torrents will automatically start when Rustatio++ starts.')}
                </span>
              </span>
            </label>
            {#if watchStatus}
              <div class="text-[0.6875rem] text-muted-foreground pt-0.5 leading-tight">
                {t('Active path:')} <span class="text-foreground">{watchStatus.watch_dir}</span>
              </div>
            {/if}
            <div class="text-[0.6875rem] text-muted-foreground leading-tight">
              {t('Preset selected:')}
              <span class="text-foreground">{watchDefaultPresetName}</span>
            </div>
          </div>

          <div class="space-y-1.5 border border-border bg-background p-2">
            <div
              class="flex items-center gap-2 text-[0.625rem] uppercase tracking-wider text-muted-foreground"
            >
              <Search size={11} />
              {t('Filter')}
            </div>
            <input
              type="text"
              class="h-8 w-full border border-input bg-background px-2.5 text-xs text-foreground"
              placeholder={t('Name or path')}
              bind:value={searchQuery}
            />
            <div class="flex flex-wrap gap-1">
              {#each statusTabs as tab (tab.key)}
                <button
                  onclick={() => (statusFilter = tab.key)}
                  class={cn(
                    'h-6 border px-2 text-[0.625rem] transition-colors cursor-pointer',
                    statusFilter === tab.key
                      ? 'border-primary/40 bg-primary/15 text-primary'
                      : 'border-border bg-background text-muted-foreground hover:text-foreground'
                  )}
                >
                  {tab.label}
                </button>
              {/each}
            </div>
          </div>

          <div class="border border-border bg-background/60 p-2">
            <div class="mb-1.5 text-[0.625rem] uppercase tracking-wider text-muted-foreground">
              {t('Overview')}
            </div>
            <div class="grid grid-cols-2 gap-x-2 gap-y-1 text-[0.625rem] leading-tight">
              <div
                class="flex items-center justify-between border border-border bg-card px-1.5 py-0.5"
              >
                <span>{t('Folders')}</span><span class="tabular-nums font-semibold">
                  {folderCount}
                </span>
              </div>
              <div
                class="flex items-center justify-between border border-border bg-card px-1.5 py-0.5"
              >
                <span>{t('Files')}</span><span class="tabular-nums font-semibold">{fileCount}</span>
              </div>
              <div
                class="flex items-center justify-between border border-stat-upload/40 bg-stat-upload/10 px-1.5 py-0.5"
              >
                <span>{t('Loaded')}</span><span class="tabular-nums font-semibold text-stat-upload">
                  {loadedCount}
                </span>
              </div>
              <div
                class="flex items-center justify-between border border-border bg-card px-1.5 py-0.5"
              >
                <span>{t('On disk')}</span><span class="tabular-nums font-semibold">
                  {totalOnDiskCount}
                </span>
              </div>
            </div>
            <div class="mt-1.5 grid grid-cols-2 gap-1">
              <Button onclick={expandAll} size="sm" variant="outline" class="h-7">
                {t('Expand')}
              </Button>
              <Button onclick={collapseAll} size="sm" variant="outline" class="h-7">
                {t('Collapse')}
              </Button>
            </div>
          </div>
        </section>

        <section class="min-w-0 overflow-hidden border border-border bg-card">
          <div
            class="sticky top-0 z-10 grid grid-cols-[minmax(0,1fr)_96px_78px_84px] gap-2 border-b border-border bg-muted px-2 py-1 text-[0.625rem] uppercase tracking-wider text-muted-foreground"
          >
            <div class="flex items-center gap-2">
              <input
                use:indeterminate={someVisibleSelected}
                type="checkbox"
                checked={allVisibleSelected}
                disabled={visibleFilePaths.length === 0 || deletingSelected || reloadingSelected}
                onchange={event => toggleVisibleSelection(event.currentTarget.checked)}
                class="h-3.5 w-3.5 rounded-sm border border-primary/50 bg-background accent-primary disabled:opacity-50"
                title={t('Select visible files')}
                aria-label={t('Select visible files')}
              />
              <span>{t('Select visible')}</span>
            </div>
            <div>{t('Status')}</div>
            <div>{t('Size')}</div>
            <div>{t('Actions')}</div>
          </div>

          <div class="max-h-[74vh] overflow-y-auto">
            {#if error}
              <div
                class="m-2 border border-stat-leecher/40 bg-stat-leecher/10 px-2.5 py-1.5 text-xs text-stat-leecher"
              >
                {error}
              </div>
            {/if}

            {#if filteredFiles.length === 0 && !isLoading}
              <div class="py-8 text-center text-xs text-muted-foreground">
                {t('No files match current filters.')}
              </div>
            {:else}
              {#each displayRows as row (row.id)}
                {#if row.type === 'folder'}
                  {@const folderPath = row.path}
                  {@const count = row.count || 0}
                  {@const busy = deletingFolder === (folderPath || '/')}
                  {@const select = folderSelectionState.get(folderPath)}
                  <div
                    class={cn(
                      'group grid grid-cols-[minmax(0,1fr)_96px_78px_84px] gap-2 px-2 py-1 border-b border-border/60 items-center',
                      row.depth === 0 ? 'bg-muted/30' : 'bg-muted/10 hover:bg-muted/20'
                    )}
                  >
                    <button
                      onclick={() => toggleFolder(folderPath)}
                      class="flex items-center gap-1.5 min-w-0 text-left"
                      style="padding-left: {row.depth * 0.625}rem"
                    >
                      <input
                        use:indeterminate={Boolean(select?.some)}
                        type="checkbox"
                        checked={Boolean(select?.all)}
                        disabled={!select ||
                          select.total === 0 ||
                          busy ||
                          deletingSelected ||
                          reloadingSelected}
                        onchange={event => {
                          event.stopPropagation();
                          toggleFolderSelection(folderPath, event.currentTarget.checked);
                        }}
                        onclick={event => event.stopPropagation()}
                        class="h-3.5 w-3.5 rounded-sm border border-primary/50 bg-background accent-primary disabled:opacity-50"
                        title={t('Select files in this folder (visible only)')}
                        aria-label={t('Select folder files')}
                      />
                      <ChevronRight
                        size={12}
                        class={cn('transition-transform', row.isExpanded && 'rotate-90')}
                      />
                      {#if row.isExpanded}
                        <FolderOpen size={13} class="text-primary" />
                      {:else}
                        <Folder size={13} class="text-primary" />
                      {/if}
                      <span class="truncate text-xs font-medium">{row.name}</span>
                      <span
                        class="inline-flex items-center border border-border bg-muted px-1.5 py-px text-[0.5625rem] tabular-nums text-muted-foreground"
                      >
                        {count}
                      </span>
                    </button>
                    <div class="text-[0.6875rem] text-muted-foreground">{t('Folder')}</div>
                    <div class="text-[0.6875rem] text-muted-foreground">-</div>
                    <div class="flex items-center justify-end">
                      <Button
                        onclick={event => {
                          event.stopPropagation();
                          handleDeleteFolder(folderPath);
                        }}
                        size="icon"
                        variant="outline"
                        class="h-6 w-6 text-stat-leecher border-stat-leecher/30 hover:bg-stat-leecher/10"
                        disabled={count === 0 || busy || reloadingSelected}
                        title={t('Delete all files in this folder')}
                      >
                        {#snippet children()}
                          {#if busy}
                            <RotateCw size={11} class="animate-spin" />
                          {:else}
                            <Trash2 size={11} />
                          {/if}
                        {/snippet}
                      </Button>
                    </div>
                  </div>
                {:else}
                  {@const file = filteredMap.get(row.path)}
                  {@const StatusIcon = getStatusIcon(file?.status)}
                  {@const isSelected = selectedPaths.has(String(row.path))}
                  <div
                    class={cn(
                      'group grid grid-cols-[minmax(0,1fr)_96px_78px_84px] gap-2 px-2 py-1 border-b border-border/60 items-center hover:bg-muted/15',
                      isSelected && 'bg-primary/10'
                    )}
                    onclick={event => handleFileRowClick(event, row.path)}
                    onkeydown={event => handleFileRowKeydown(event, row.path)}
                    role="button"
                    tabindex="0"
                    aria-label={t('Select file {value}', { value: file?.name || row.name })}
                  >
                    <div
                      class="flex items-center gap-1.5 min-w-0"
                      style="padding-left: {0.625 + row.depth * 0.625}rem"
                    >
                      <input
                        type="checkbox"
                        checked={isSelected}
                        onchange={event =>
                          toggleFileSelected(
                            row.path,
                            event.currentTarget.checked,
                            Boolean(event.shiftKey)
                          )}
                        onclick={event => event.stopPropagation()}
                        onkeydown={event => event.stopPropagation()}
                        disabled={deletingSelected ||
                          reloadingSelected ||
                          deletingFile === row.path}
                        class="h-3.5 w-3.5 rounded-sm border border-primary/50 bg-background accent-primary disabled:opacity-50"
                        title={t('Select file')}
                        aria-label={t('Select file')}
                      />
                      <File size={12} class="text-muted-foreground" />
                      <div class="min-w-0">
                        <div class="truncate text-xs font-medium">{file?.name || row.name}</div>
                        <div
                          class="truncate text-[0.625rem] leading-tight text-muted-foreground/70 group-hover:text-muted-foreground"
                          title={row.path}
                        >
                          {row.path}
                        </div>
                      </div>
                    </div>
                    <div class="flex items-center justify-end gap-1">
                      {#if duplicateFiles.has(row.path)}
                        <span
                          class="inline-flex items-center border border-border bg-muted/40 px-1.5 py-px text-[0.5625rem] uppercase tracking-wider text-muted-foreground"
                          title={t('Same torrent as {value} — shares its instance', {
                            value: duplicateFiles.get(row.path),
                          })}
                        >
                          {t('duplicate')}
                        </span>
                      {/if}
                      <span
                        class={cn(
                          'inline-flex items-center gap-1 border px-1.5 py-px text-[0.5625rem] uppercase tracking-wider',
                          getStatusBadge(file?.status)
                        )}
                      >
                        <StatusIcon size={10} />
                        {file?.status || 'unknown'}
                      </span>
                    </div>
                    <div class="text-[0.6875rem] text-muted-foreground">
                      {formatBytes(file?.size || 0)}
                    </div>
                    <div class="flex items-center justify-end gap-1">
                      <Button
                        onclick={() => handleReloadFile(row.path)}
                        onkeydown={event => event.stopPropagation()}
                        disabled={reloadingSelected ||
                          deletingSelected ||
                          reloadingFile === row.path}
                        size="icon"
                        variant="outline"
                        class="h-6 w-6"
                        title={t('Reload file')}
                      >
                        {#snippet children()}
                          <RotateCw
                            size={11}
                            class={cn(reloadingFile === row.path && 'animate-spin')}
                          />
                        {/snippet}
                      </Button>
                      <Button
                        onclick={() => handleDeleteFile(row.path)}
                        onkeydown={event => event.stopPropagation()}
                        disabled={reloadingSelected ||
                          deletingSelected ||
                          deletingFile === row.path}
                        size="icon"
                        variant="outline"
                        class="h-6 w-6 text-stat-leecher border-stat-leecher/30 hover:bg-stat-leecher/10"
                        title={t('Delete file')}
                      >
                        {#snippet children()}
                          {#if deletingFile === row.path}
                            <X size={11} />
                          {:else}
                            <Trash2 size={11} />
                          {/if}
                        {/snippet}
                      </Button>
                    </div>
                  </div>
                {/if}
              {/each}
            {/if}
          </div>
        </section>
      </div>
    {/if}
  </div>
</div>

<ConfirmDialog
  bind:open={actionConfirmVisible}
  title={actionConfirmTitle}
  message={actionConfirmMessage}
  cancelLabel={actionConfirmCancelLabel}
  confirmLabel={actionConfirmOkLabel}
  kind={actionConfirmKind === 'warning' ? 'warning' : 'info'}
  titleId="watch-action-confirm-title"
  onCancel={() => resolveActionConfirm(false)}
  onConfirm={() => resolveActionConfirm(true)}
  disableConfirm={actionConfirmShowArchive && archiveIncomplete($archiveSettings)}
>
  {#if actionConfirmShowArchive}
    <ArchiveOption idPrefix="watch-archive" />
  {/if}
</ConfirmDialog>
