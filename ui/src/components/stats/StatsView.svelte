<script>
  import { t } from '$lib/i18n/index.js';
  import { onDestroy, onMount } from 'svelte';
  import { get } from 'svelte/store';
  import { api, getRunMode } from '$lib/api.js';
  import { instances, instanceActions } from '$lib/core/instanceStore.js';
  import { gridActions } from '$lib/grid/gridStore.js';
  import { formatBytes, formatRate } from '$lib/core/format.js';
  import { cn } from '$lib/core/utils.js';
  import Button from '$lib/components/ui/button.svelte';
  import Select from '$lib/components/ui/select.svelte';
  import StatusBadge from '../common/StatusBadge.svelte';
  import TrackerBadge from '../grid/TrackerBadge.svelte';
  import {
    buildStatsInstances,
    computeOverview,
    configToPatch,
    patchToConfig,
  } from '$lib/stats/statsModel.js';
  import {
    createEntry,
    loadHistory,
    planUndo,
    recordChange,
    saveHistory,
    stillUndoable,
    UNDO_HOURS,
  } from '$lib/stats/fixHistory.js';
  import { checkBandwidth, findConsistencyIssues, mergeProposals } from '$lib/stats/consistency.js';
  import {
    describePatch,
    evaluateDetection,
    proposalsOf,
    proposeAllFixes,
    stoppingOf,
    summarize,
    worstImportances,
  } from '$lib/stats/detection.js';
  import { importanceText } from '$lib/stats/detectionTips.js';
  import FixDialog from './FixDialog.svelte';
  import RuleCheck from './RuleCheck.svelte';
  import ImportanceBadge from '../common/ImportanceBadge.svelte';
  import { kbpsToMbps, settingsToLimits, statsSettings } from '$lib/stats/statsSettings.js';
  import {
    ChartColumnBig,
    RefreshCw,
    TriangleAlert,
    CircleCheck,
    CircleHelp,
    ChevronRight,
    Undo2,
    Wrench,
  } from '@lucide/svelte';

  const REFRESH_MS = 5000;

  let statsInstances = $state([]);
  let loading = $state(true);
  let loadError = $state('');
  let applying = $state(false);
  let notice = $state({ tone: 'info', text: '' });
  let timer = null;

  let settings = $derived($statsSettings);
  let limits = $derived(settingsToLimits(settings));
  let overview = $derived(computeOverview(statsInstances, { groupBy: settings.groupBy }));
  let consistency = $derived(findConsistencyIssues(statsInstances, { groupBy: settings.groupBy }));
  let bandwidth = $derived(
    checkBandwidth(statsInstances, limits, {
      groupBy: settings.groupBy,
      includeRandomMargin: settings.includeRandomMargin,
    })
  );
  let overBandwidth = $derived(bandwidth.groups.filter(group => group.over));
  let detectionContext = $derived({
    limits,
    groupBy: settings.groupBy,
    includeRandomMargin: settings.includeRandomMargin,
    maxStopRatio: settings.maxStopRatio,
  });
  let detection = $derived(evaluateDetection(statsInstances, detectionContext));
  let detectionSummary = $derived(summarize(detection));
  let detectionIds = $derived(worstImportances(detection));
  let issueCount = $derived(consistency.reduce((sum, group) => sum + group.issues.length, 0));

  let lastLoad = 0;
  // Settings of each torrent as the app gives them: what undoing a fix goes back to
  let configs = new Map();
  let history = $state.raw(loadHistory());

  // Returns false when the instances could not be read: the page keeps the last known ones
  async function load() {
    const turn = ++lastLoad;
    try {
      const serverInstances = await api.listInstances();
      // An older answer must not replace a newer one
      if (turn !== lastLoad) return true;
      // The app knows every torrent, except in the browser build that keeps them in the store.
      // Elsewhere the store may still hold a torrent that the daemon has just deleted.
      const storeInstances = getRunMode() === 'wasm' ? get(instances) : [];
      configs = new Map((serverInstances || []).map(inst => [String(inst.id), inst.config]));
      statsInstances = buildStatsInstances(serverInstances || [], storeInstances);
      history = stillUndoable(history);
      loadError = '';
      return true;
    } catch (error) {
      if (turn === lastLoad) loadError = error?.message || t('Failed to load instances.');
      return false;
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    load();
    timer = setInterval(() => {
      if (!applying && !document.hidden) load();
    }, REFRESH_MS);
    document.addEventListener('visibilitychange', refreshWhenShown);
  });

  onDestroy(() => {
    clearInterval(timer);
    document.removeEventListener('visibilitychange', refreshWhenShown);
  });

  // Nothing is fetched while the tab is hidden: catch up as soon as it is shown again
  function refreshWhenShown() {
    if (!applying && !document.hidden) load();
  }

  function updateSetting(key, value) {
    statsSettings.update(current => ({ ...current, [key]: value }));
  }

  function updateMbps(key, event) {
    const value = Number(event.currentTarget.value);
    if (Number.isFinite(value) && value > 0) updateSetting(key, value);
  }

  // Confirmation being shown: what is asked, and how to work it out again
  let request = $state.raw(null);

  // `propose` and `stops` give the fixes, and those that would stop their torrent at once, from
  // the instances shown at the time of the call
  function askFix(label, propose, stops = () => []) {
    const fixes = mergeProposals(propose());
    const stopping = mergeProposals(stops());
    if (applying || fixes.length + stopping.length === 0) return;
    // Nothing to go back to in the browser build, that forgets everything anyway
    request = { label, fixes, stopping, propose, stops, undoHours: configs.size && UNDO_HOURS };
  }

  /** Runs `work` (which gives the notice to show) with the page locked. */
  async function locked(work) {
    request = null;
    applying = true;
    notice = { tone: 'info', text: '' };
    try {
      // The daemon may have changed or deleted torrents since the page was read
      if (await load()) notice = await work();
    } catch (error) {
      notice = { tone: 'error', text: error?.message || t('Failed to apply the changes.') };
    } finally {
      applying = false;
    }
  }

  /** Sends `changes` ({ instance, patch, config }) and refreshes the screens. */
  async function send(changes) {
    const result =
      changes.length > 0
        ? await api.bulkUpdateConfigs(
            changes.map(({ instance, config }) => ({ id: instance.id, config }))
          )
        : null;
    const failed = result?.failed ?? [];
    const failedIds = new Set(failed.map(entry => String(entry?.id)));
    const updated = changes.filter(({ instance }) => !failedIds.has(instance.id));
    for (const { instance, patch } of updated) {
      instanceActions.updateInstance(instance.id, patch);
    }
    await instanceActions.ensureInstances(updated.map(({ instance }) => instance.id));
    await gridActions.fetchSummaries();
    await load();
    return { failed, failedIds, updated };
  }

  const failureNotice = failed => ({
    tone: 'error',
    text: t('{count} torrent(s) could not be updated: {error}', {
      count: failed.length,
      error: failed[0]?.error ?? t('unknown error'),
    }),
  });

  function applyFix({ label, fixes, stopping, propose, stops }, includeStopping) {
    return locked(async () => {
      // The fixes are worked out again from the current settings, for the confirmed torrents only
      const among = list => {
        const ids = new Set(list.map(({ instance }) => instance.id));
        return ({ instance }) => ids.has(instance.id);
      };
      const shown = new Map(
        mergeProposals([...fixes, ...(includeStopping ? stopping : [])]).map(
          ({ instance, patch }) => [instance.id, patch]
        )
      );
      const changes = mergeProposals([
        ...propose().filter(among(fixes)),
        ...(includeStopping ? stops().filter(among(stopping)) : []),
      ])
        // Nothing that was not listed: a change that has become necessary since is left for later
        .map(({ instance, patch }) => {
          const listed = shown.get(instance.id) ?? {};
          const kept = Object.fromEntries(Object.entries(patch).filter(([key]) => key in listed));
          return { instance, patch: kept, config: patchToConfig(kept) };
        })
        .filter(({ config }) => Object.keys(config).length > 0);

      // Written before sending: a fix whose answer gets lost can still be undone
      const entry = createEntry(
        label,
        changes.map(({ instance, config }) =>
          recordChange(instance, configs.get(instance.id), config)
        )
      );
      if (entry.changes.length > 0) history = saveHistory([entry, ...history]);

      const { failed, failedIds, updated } = await send(changes);
      if (failed.length > 0) {
        const done = { ...entry, changes: entry.changes.filter(({ id }) => !failedIds.has(id)) };
        history = saveHistory(history.map(item => (item.id === entry.id ? done : item)));
        return failureNotice(failed);
      }
      const text = t('{count} torrent(s) updated.', { count: updated.length });
      // The browser may have had no room for it
      const lost = entry.changes.length > 0 && !history.some(item => item.id === entry.id);
      return {
        tone: 'success',
        text: lost ? `${text} ${t('This fix is too large to be undone later.')}` : text,
      };
    });
  }

  function undoChanges(entry) {
    const { restores, gone, kept } = planUndo(entry, configs);
    const byId = new Map(statsInstances.map(instance => [instance.id, instance]));
    const changes = restores
      .filter(({ id }) => byId.has(id))
      .map(({ id, config }) => ({ instance: byId.get(id), config, patch: configToPatch(config) }));
    return { changes, gone, kept };
  }

  function forget(entry) {
    history = saveHistory(history.filter(item => item.id !== entry.id));
  }

  function askUndo(entry) {
    if (applying) return;
    const { changes, gone, kept } = undoChanges(entry);
    if (changes.length === 0) {
      forget(entry);
      notice = {
        tone: 'info',
        text: t('Nothing left to undo: these settings were changed again since, or deleted.'),
      };
      return;
    }
    request = {
      label: t('Undo: {label}', { label: entry.label }),
      undo: entry,
      fixes: changes,
      stopping: [],
      notes: [
        ...(kept > 0
          ? [
              t('{count} torrent(s) changed again since: these newer values are kept.', {
                count: kept,
              }),
            ]
          : []),
        ...(gone > 0
          ? [t('{count} torrent(s) deleted since: they cannot be brought back.', { count: gone })]
          : []),
        t('A torrent stopped since then is not started again.'),
      ],
    };
  }

  function applyUndo({ undo, fixes }) {
    return locked(async () => {
      const confirmed = new Set(fixes.map(({ instance }) => instance.id));
      const changes = undoChanges(undo).changes.filter(({ instance }) =>
        confirmed.has(instance.id)
      );
      const { failed, updated } = await send(changes);
      if (failed.length > 0) return failureNotice(failed);
      forget(undo);
      return {
        tone: 'success',
        text: t('Fix undone on {count} torrent(s).', { count: updated.length }),
      };
    });
  }

  const confirmRequest = includeStopping =>
    request.undo ? applyUndo(request) : applyFix(request, includeStopping);

  // Without a key: every announce URL
  const fixConsistency = key =>
    askFix(t('Align client and port with the majority of each announce URL.'), () =>
      consistency.filter(group => !key || group.key === key).flatMap(group => group.issues)
    );
  const fixBandwidth = key =>
    askFix(t('Reduce the rates so each announce URL stays under the limit.'), () =>
      overBandwidth.filter(group => !key || group.key === key).flatMap(group => group.patches)
    );

  const fixLabels = {
    history: () => t('Align client and port with the majority of each announce URL.'),
    rates: () => t('Reduce the rates so each announce URL stays under the limit.'),
    randomize: () => t('Enable rate randomization.'),
    progressive: () => t('Enable progressive rates (from half of the configured rate up to it).'),
    round: () => t('Shift the round rates by a few KB/s.'),
    completion: () => t('Mark the torrents as complete (100%).'),
    overdo: () => t('Stop at ratio {maxStopRatio}.', { maxStopRatio: settings.maxStopRatio }),
  };
  const fixDetection = id => {
    const checks = () => detection.filter(check => check.id === id);
    askFix(
      fixLabels[id](),
      () => checks().flatMap(proposalsOf),
      () => stoppingOf(checks())
    );
  };
  const fixEverything = () =>
    askFix(
      t('Apply every fix of the detection tips.'),
      () => proposeAllFixes(statsInstances, detectionContext),
      () => stoppingOf(detection)
    );

  const toneClass = {
    success: 'border-stat-upload/40 text-stat-upload',
    error: 'border-stat-danger/40 text-stat-danger',
    info: 'border-border text-foreground',
  };

  const inputClass =
    'h-8 w-24 border border-input bg-background px-2 text-xs text-foreground focus:border-ring focus:outline-none focus:ring-1 focus:ring-ring/50';
  const cardClass = 'border border-border bg-card';
  const headClass =
    'flex flex-wrap items-center justify-between gap-2 border-b border-border px-3 py-2';
  const titleClass =
    'text-[0.6875rem] font-semibold uppercase tracking-[0.16em] text-muted-foreground';
  const thClass = 'px-3 py-1.5 text-left font-medium text-muted-foreground';
  const tdClass = 'px-3 py-1.5';

  const stateOrder = ['running', 'idle', 'starting', 'paused', 'stopping', 'stopped'];
  let stateEntries = $derived(
    Object.entries(overview.states).sort(
      ([a], [b]) =>
        (stateOrder.indexOf(a) + 1 || 99) - (stateOrder.indexOf(b) + 1 || 99) || a.localeCompare(b)
    )
  );

  // Same colors as the grid: upload green, download blue ("leecher"), ratio green from 1.
  // Full class names (Tailwind only keeps the classes it can read in the source)
  const cellBar = { upload: 'bg-stat-upload', leecher: 'bg-stat-leecher' };
  const cellText = { upload: 'text-stat-upload', leecher: 'text-stat-leecher' };
  const ratioTone = ratio => (ratio >= 1 ? 'text-stat-upload' : 'text-stat-ratio');
  const faviconOf = host => (host ? `https://${host}/favicon.ico` : '');
  const percent = (value, max) => (max > 0 ? Math.min(100, (value / max) * 100) : 0);
  const mbps = kbps => `${kbpsToMbps(kbps).toFixed(1)} Mbps`;
  const describeClient = (client, version) => (version ? `${client} ${version}` : client);
</script>

<div class="w-full max-w-none space-y-3">
  <div class="flex flex-wrap items-center justify-between gap-2">
    <h1
      class="flex items-center gap-2 text-[0.6875rem] font-semibold uppercase tracking-[0.16em] text-muted-foreground"
    >
      <ChartColumnBig size={14} />
      {t('Statistics')}
    </h1>
    <Button variant="outline" size="sm" onclick={load} disabled={loading || applying}>
      <RefreshCw size={12} class={cn(loading && 'animate-spin')} />
      {t('Refresh')}
    </Button>
  </div>

  {#if loadError}
    <div class="border border-stat-danger/40 bg-stat-danger/10 px-2.5 py-1.5 text-xs">
      <span class="font-medium text-stat-danger">{loadError}</span>
    </div>
  {/if}

  {#if notice.text}
    <div class={cn('border px-2.5 py-1.5 text-xs', toneClass[notice.tone])}>{notice.text}</div>
  {/if}

  <!-- Key figures -->
  <div class="grid grid-cols-2 gap-2 md:grid-cols-3 xl:grid-cols-6">
    {#each [{ label: t('Torrents'), value: overview.totals.count, hint: t( '{active} active', { active: overview.totals.active } ), tone: 'text-foreground' }, { label: t('Uploaded'), value: formatBytes(overview.totals.uploaded), tone: 'text-stat-upload' }, { label: t('Downloaded'), value: formatBytes(overview.totals.downloaded), tone: 'text-stat-leecher' }, { label: t('Ratio'), value: overview.totals.ratio.toFixed(2), hint: t('uploaded / completed size'), tone: ratioTone(overview.totals.ratio) }, { label: t('Upload now'), value: formatRate(overview.totals.currentUp), hint: mbps(overview.totals.currentUp), tone: 'text-stat-upload' }, { label: t('Download now'), value: formatRate(overview.totals.currentDown), hint: mbps(overview.totals.currentDown), tone: 'text-stat-leecher' }] as tile (tile.label)}
      <div class={cn(cardClass, 'px-3 py-2')}>
        <div class="text-[0.625rem] uppercase tracking-wider text-muted-foreground">
          {tile.label}
        </div>
        <div class={cn('text-lg font-semibold tabular-nums', tile.tone)}>{tile.value}</div>
        {#if tile.hint}
          <div class="text-[0.625rem] text-muted-foreground">{tile.hint}</div>
        {/if}
      </div>
    {/each}
  </div>

  <!-- Limits -->
  <section class={cardClass}>
    <div class={headClass}>
      <h2 class={titleClass}>{t('Line limits')}</h2>
      <span class="text-[0.625rem] text-muted-foreground">
        {t('Applied to each announce URL. 1 Gbps = 1000 Mbps.')}
      </span>
    </div>
    <div class="flex flex-wrap items-end gap-4 px-3 py-2 text-xs">
      <label class="space-y-1">
        <span class="block text-muted-foreground">{t('Max upload (Mbps)')}</span>
        <input
          type="number"
          min="1"
          step="10"
          class={inputClass}
          value={settings.uploadMbps}
          onchange={event => updateMbps('uploadMbps', event)}
        />
      </label>
      <label class="space-y-1">
        <span class="block text-muted-foreground">{t('Max download (Mbps)')}</span>
        <input
          type="number"
          min="1"
          step="10"
          class={inputClass}
          value={settings.downloadMbps}
          onchange={event => updateMbps('downloadMbps', event)}
        />
      </label>
      <label class="space-y-1">
        <span class="block text-muted-foreground">{t('Same announce URL means')}</span>
        <Select
          class="w-56"
          value={settings.groupBy}
          onchange={event => updateSetting('groupBy', event.currentTarget.value)}
        >
          <option value="announce">{t('Same announce URL (without passkey)')}</option>
          <option value="host">{t('Same tracker host')}</option>
        </Select>
      </label>
      <label class="space-y-1">
        <span class="block text-muted-foreground">{t('Stop ratio proposed by the fixes')}</span>
        <input
          type="number"
          min="0.5"
          step="0.5"
          class={inputClass}
          value={settings.maxStopRatio}
          onchange={event => {
            const value = Number(event.currentTarget.value);
            if (Number.isFinite(value) && value > 0) updateSetting('maxStopRatio', value);
          }}
        />
      </label>
      <label class="flex items-center gap-2 pb-2">
        <input
          type="checkbox"
          checked={settings.includeRandomMargin}
          onchange={event => updateSetting('includeRandomMargin', event.currentTarget.checked)}
        />
        <span>{t('Count the random rate margin')}</span>
      </label>
    </div>
  </section>

  <!-- Recent fixes -->
  {#if history.length > 0}
    <section class={cardClass}>
      <div class={headClass}>
        <h2 class={titleClass}>{t('Recent fixes')}</h2>
        <span class="text-[0.625rem] text-muted-foreground">
          {t('Can be undone for {hours} hours, from this browser.', { hours: UNDO_HOURS })}
        </span>
      </div>
      <ul class="divide-y divide-border text-xs">
        {#each history as entry (entry.id)}
          <li class="flex flex-wrap items-center gap-2 px-3 py-1.5">
            <span class="whitespace-nowrap tabular-nums text-muted-foreground">
              {new Date(entry.time).toLocaleString([], {
                weekday: 'short',
                hour: '2-digit',
                minute: '2-digit',
              })}
            </span>
            <span class="min-w-40 flex-1 text-foreground">
              {entry.label}
              <span class="text-muted-foreground">
                · {t('{count} torrent(s)', { count: entry.changes.length })}
              </span>
            </span>
            <Button variant="outline" size="sm" onclick={() => askUndo(entry)} disabled={applying}>
              <Undo2 size={12} />
              {t('Undo')}
            </Button>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  <!-- Detection tips -->
  <section class={cardClass}>
    <div class={headClass}>
      <h2 class={titleClass}>{t('Detection tips')}</h2>
      <div class="flex flex-wrap items-center gap-2 text-xs">
        {#if detectionSummary.failing === 0}
          <span class="flex items-center gap-1.5 text-stat-upload">
            <CircleCheck size={14} />
            {t('Everything checked follows the tips')}
          </span>
        {:else}
          {#each ['critical', 'high', 'medium'] as level (level)}
            {#if detectionSummary.byLevel[level] > 0}
              <span class="flex items-center gap-1">
                <ImportanceBadge importance={level} />
                <span class={cn('tabular-nums font-semibold', importanceText(level))}>
                  {detectionSummary.byLevel[level]}
                </span>
              </span>
            {/if}
          {/each}
        {/if}
        {#if detectionSummary.fixable > 0}
          <Button size="sm" onclick={fixEverything} disabled={applying}>
            <Wrench size={12} />
            {t('Fix all ({fixable})', { fixable: detectionSummary.fixable })}
          </Button>
        {/if}
      </div>
    </div>
    <div class="divide-y divide-border">
      {#each detection as check (check.id)}
        <details class="group px-3 py-2 text-xs">
          <summary class="flex cursor-pointer list-none flex-wrap items-center gap-2">
            <ChevronRight
              size={12}
              class="flex-shrink-0 text-muted-foreground transition-transform group-open:rotate-90"
            />
            {#if check.status === 'ok'}
              <CircleCheck size={14} class="flex-shrink-0 text-stat-upload" />
            {:else if check.status === 'manual'}
              <CircleHelp size={14} class="flex-shrink-0 text-muted-foreground" />
            {:else}
              <TriangleAlert size={14} class={cn('flex-shrink-0', importanceText(check.status))} />
            {/if}
            <span class="font-medium text-foreground">{check.tip.title}</span>
            <ImportanceBadge importance={check.tip.importance} />
            <span
              class={cn(
                'flex-1 text-[0.6875rem]',
                check.findings.length > 0 ? importanceText(check.status) : 'text-muted-foreground'
              )}
            >
              {#if check.manual}
                {t('Not verifiable')}
              {:else if check.findings.length > 0}
                {t('{length} torrent(s) concerned', { length: check.findings.length })}
              {:else}
                OK
              {/if}
            </span>
            {#if check.fixable.length + stoppingOf([check]).length > 0}
              <Button
                variant="outline"
                size="sm"
                onclick={event => {
                  event.preventDefault();
                  fixDetection(check.id);
                }}
                disabled={applying}
              >
                <Wrench size={12} />
                {check.fixable.length > 0
                  ? t('Fix {length}', { length: check.fixable.length })
                  : t('Review {length}', { length: stoppingOf([check]).length })}
              </Button>
            {/if}
          </summary>
          <p class="mt-1.5 text-[0.6875rem] text-muted-foreground">
            {check.tip.description}
          </p>
          {#if check.detail}
            <p class="mt-1 text-[0.6875rem] text-foreground">{check.detail}</p>
          {/if}
          {#if check.findings.length > 0}
            <table class="mt-1.5 w-full">
              <thead>
                <tr class="text-[0.625rem] uppercase tracking-wider">
                  <th class={cn(thClass, 'w-2/5')}>{t('Torrent')}</th>
                  <th class={thClass}>{t('Problem')}</th>
                  <th class={thClass}>{t('Fix')}</th>
                </tr>
              </thead>
              <tbody>
                {#each check.findings as entry (entry.instance.id)}
                  <tr class="border-t border-border/50">
                    <td class={cn(tdClass, 'max-w-0 truncate')} title={entry.instance.name}>
                      {entry.instance.name}
                    </td>
                    <td class={cn(tdClass, importanceText(check.tip.importance))}>
                      {entry.message}
                    </td>
                    <td class={cn(tdClass, 'text-stat-upload')}>
                      {describePatch(entry.instance, entry.patch).join(', ') || '—'}
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          {/if}
        </details>
      {/each}
    </div>
  </section>

  <!-- Daemon rules: no daemon in the browser build -->
  {#if getRunMode() !== 'wasm'}
    <RuleCheck />
  {/if}

  <!-- Consistency -->
  <section class={cardClass}>
    <div class={headClass}>
      <h2 class={cn(titleClass, 'flex items-center gap-2')}>
        {t('Consistency check')}
        <ImportanceBadge importance="high" />
      </h2>
      {#if consistency.length > 0}
        <Button size="sm" onclick={() => fixConsistency()} disabled={applying}>
          <Wrench size={12} />
          {t('Fix all ({issueCount})', { issueCount })}
        </Button>
      {/if}
    </div>
    {#if consistency.length === 0}
      <div class="flex items-center gap-2 px-3 py-3 text-xs text-stat-upload">
        <CircleCheck size={14} />
        {t('Every announce URL uses a single client and a single port.')}
      </div>
    {:else}
      <div class="divide-y divide-border">
        {#each consistency as group (group.key)}
          <div class="px-3 py-2 text-xs">
            <div class="flex flex-wrap items-center justify-between gap-2">
              <div class="min-w-0">
                <div class="flex items-center gap-1.5 font-medium text-foreground">
                  <TriangleAlert size={12} class="flex-shrink-0 text-stat-ratio" />
                  <span class="truncate" title={group.key}>{group.key}</span>
                </div>
                <div class="text-muted-foreground">
                  {t('{count} torrents · majority:', { count: group.count })}
                  {#if group.client}
                    {describeClient(group.client.value, group.client.version)}
                    ({group.client.count}/{group.count}){group.client.tie ? t(' (tie)') : ''}
                  {/if}
                  {#if group.port}
                    {t('· port {port} ({count}/{total})', {
                      port: group.port.value,
                      count: group.port.count,
                      total: group.count,
                    })}{group.port.tie ? t(' (tie)') : ''}
                  {/if}
                </div>
              </div>
              <Button
                variant="outline"
                size="sm"
                onclick={() => fixConsistency(group.key)}
                disabled={applying}
              >
                <Wrench size={12} />
                {t('Fix {length}', { length: group.issues.length })}
              </Button>
            </div>
            <table class="mt-1.5 w-full">
              <thead>
                <tr class="text-[0.625rem] uppercase tracking-wider">
                  <th class={thClass}>{t('Torrent')}</th>
                  <th class={thClass}>{t('Client')}</th>
                  <th class={thClass}>{t('Port')}</th>
                </tr>
              </thead>
              <tbody>
                {#each group.issues as issue (issue.instance.id)}
                  <tr class="border-t border-border/50">
                    <td class={cn(tdClass, 'max-w-0 truncate')} title={issue.instance.name}>
                      {issue.instance.name}
                    </td>
                    <td class={tdClass}>
                      <span class={issue.patch.selectedClient ? 'text-stat-ratio' : ''}>
                        {describeClient(issue.instance.client, issue.instance.clientVersion)}
                      </span>
                      {#if issue.patch.selectedClient}
                        <span class="text-stat-upload">
                          → {describeClient(
                            issue.patch.selectedClient,
                            issue.patch.selectedClientVersion
                          )}
                        </span>
                      {/if}
                    </td>
                    <td class={tdClass}>
                      <span class={issue.patch.port ? 'text-stat-ratio' : ''}>
                        {issue.instance.port}
                      </span>
                      {#if issue.patch.port}
                        <span class="text-stat-upload">→ {issue.patch.port}</span>
                      {/if}
                    </td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
        {/each}
      </div>
    {/if}
  </section>

  <!-- Bandwidth per announce URL -->
  <section class={cardClass}>
    <div class={headClass}>
      <h2 class={cn(titleClass, 'flex items-center gap-2')}>
        {t('Bandwidth per announce URL')}
        <ImportanceBadge importance="high" />
      </h2>
      {#if overBandwidth.length > 0}
        <Button size="sm" onclick={() => fixBandwidth()} disabled={applying}>
          <Wrench size={12} />
          {t('Reduce rates ({length})', { length: overBandwidth.length })}
        </Button>
      {/if}
    </div>
    {#if bandwidth.groups.length === 0}
      <div class="px-3 py-3 text-xs text-muted-foreground">
        {t('No torrent with an announce URL.')}
      </div>
    {:else}
      <div class="overflow-x-auto">
        <table class="w-full text-xs">
          <thead>
            <tr class="text-[0.625rem] uppercase tracking-wider">
              <th class={thClass}>{t('Announce')}</th>
              <th class={thClass}>{t('Active')}</th>
              <th class={thClass}>{t('Upload (configured)')}</th>
              <th class={thClass}>{t('Download (configured)')}</th>
              <th class={thClass}></th>
            </tr>
          </thead>
          <tbody>
            {#each bandwidth.groups as group (group.key)}
              <tr class="border-t border-border/50">
                <td class={cn(tdClass, 'max-w-xs')} title={group.key}>
                  <span class="flex items-center gap-1.5">
                    <TrackerBadge
                      tracker={group.host}
                      iconUrl={faviconOf(group.host)}
                      initial={group.host?.charAt(0)?.toUpperCase()}
                    />
                    <span class="truncate text-foreground">{group.key}</span>
                  </span>
                </td>
                <td class={cn(tdClass, 'tabular-nums')}>
                  <span class="text-stat-upload">{group.active}</span>
                  <span class="text-muted-foreground">/{group.count}</span>
                </td>
                {#each [{ value: group.up, limit: limits.uploadKBps, over: group.overUp, tone: 'upload' }, { value: group.down, limit: limits.downloadKBps, over: group.overDown, tone: 'leecher' }] as cell, index (index)}
                  <td class={tdClass}>
                    <div class="flex items-center gap-2">
                      <div class="h-1.5 w-24 bg-muted">
                        <div
                          class={cn('h-full', cell.over ? 'bg-stat-danger' : cellBar[cell.tone])}
                          style="width: {percent(cell.value, cell.limit)}%"
                        ></div>
                      </div>
                      <span
                        class={cn(
                          'tabular-nums',
                          cell.over ? 'font-semibold text-stat-danger' : cellText[cell.tone]
                        )}
                      >
                        {mbps(cell.value)} / {mbps(cell.limit)}
                      </span>
                    </div>
                  </td>
                {/each}
                <td class={cn(tdClass, 'text-right')}>
                  {#if group.over}
                    <Button
                      variant="outline"
                      size="sm"
                      onclick={() => fixBandwidth(group.key)}
                      disabled={applying}
                    >
                      {t('Reduce')}
                    </Button>
                  {/if}
                </td>
              </tr>
            {/each}
          </tbody>
          <tfoot>
            <tr class="border-t border-border font-medium">
              <td class={tdClass}>{t('Total (one line)')}</td>
              <td class={tdClass}></td>
              <td
                class={cn(
                  tdClass,
                  bandwidth.total.overUp ? 'font-semibold text-stat-ratio' : 'text-stat-upload'
                )}
              >
                {mbps(bandwidth.total.up)}
              </td>
              <td
                class={cn(
                  tdClass,
                  bandwidth.total.overDown ? 'font-semibold text-stat-ratio' : 'text-stat-leecher'
                )}
              >
                {mbps(bandwidth.total.down)}
              </td>
              <td class={tdClass}></td>
            </tr>
          </tfoot>
        </table>
      </div>
      <p class="px-3 py-2 text-[0.625rem] text-muted-foreground">
        {t(
          'Only active torrents count. A reduction lowers every active torrent of the announce URL by the same percentage so the sum lands on the limit. The total is informative: all announce URLs share the same line.'
        )}
      </p>
    {/if}
  </section>

  <div class="grid gap-3 xl:grid-cols-2">
    <!-- Trackers -->
    <section class={cardClass}>
      <div class={headClass}><h2 class={titleClass}>{t('Trackers')}</h2></div>
      <div class="max-h-96 overflow-auto">
        <table class="w-full text-xs">
          <thead>
            <tr class="text-[0.625rem] uppercase tracking-wider">
              <th class={thClass}>{t('Tracker')}</th>
              <th class={thClass}>{t('Torrents')}</th>
              <th class={thClass}>{t('Uploaded')}</th>
              <th class={thClass}>{t('Downloaded')}</th>
              <th class={thClass}>{t('Up now')}</th>
            </tr>
          </thead>
          <tbody>
            {#each overview.trackers as tracker (tracker.key)}
              <tr class="border-t border-border/50">
                <td class={cn(tdClass, 'max-w-xs')} title={tracker.key}>
                  <span class="flex items-center gap-1.5">
                    <TrackerBadge
                      tracker={tracker.host}
                      iconUrl={faviconOf(tracker.host)}
                      initial={tracker.host?.charAt(0)?.toUpperCase()}
                    />
                    <span class="truncate text-foreground">{tracker.key}</span>
                  </span>
                </td>
                <td class={cn(tdClass, 'tabular-nums')}>
                  <span class="text-stat-upload">{tracker.active}</span>
                  <span class="text-muted-foreground">/{tracker.count}</span>
                </td>
                <td class={cn(tdClass, 'tabular-nums text-stat-upload')}>
                  {formatBytes(tracker.uploaded)}
                </td>
                <td class={cn(tdClass, 'tabular-nums text-stat-leecher')}>
                  {formatBytes(tracker.downloaded)}
                </td>
                <td class={cn(tdClass, 'tabular-nums text-stat-upload')}>
                  {formatRate(tracker.currentUp)}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    </section>

    <!-- Clients / states -->
    <section class={cardClass}>
      <div class={headClass}><h2 class={titleClass}>{t('Clients and states')}</h2></div>
      <div class="space-y-3 px-3 py-2 text-xs">
        <div>
          <div class="mb-1 text-[0.625rem] uppercase tracking-wider text-muted-foreground">
            {t('States')}
          </div>
          <div class="flex flex-wrap gap-1.5">
            {#each stateEntries as [state, count] (state)}
              <span class="inline-flex items-center gap-1">
                <StatusBadge {state} size="xs" />
                <span class="tabular-nums text-muted-foreground">{count}</span>
              </span>
            {/each}
          </div>
        </div>
        <div>
          <div class="mb-1 text-[0.625rem] uppercase tracking-wider text-muted-foreground">
            {t('Clients (active/total)')}
          </div>
          <div class="flex flex-wrap gap-1.5">
            {#each overview.clients as client (client.key)}
              <span class="border border-border px-1.5 py-0.5">
                {client.key} ·
                <span class="text-stat-upload">{client.active}</span>
                <span class="text-muted-foreground">/{client.count}</span>
              </span>
            {/each}
          </div>
        </div>
      </div>
    </section>
  </div>

  <!-- Top torrents -->
  <section class={cardClass}>
    <div class={headClass}><h2 class={titleClass}>{t('Top uploaded torrents')}</h2></div>
    {#if overview.topUploaded.length === 0}
      <div class="px-3 py-3 text-xs text-muted-foreground">{t('Nothing uploaded yet.')}</div>
    {:else}
      <div class="overflow-x-auto">
        <table class="w-full text-xs">
          <thead>
            <tr class="text-[0.625rem] uppercase tracking-wider">
              <th class={thClass}>{t('Torrent')}</th>
              <th class={thClass}>{t('Tracker')}</th>
              <th class={thClass}>{t('Uploaded')}</th>
              <th class={thClass}>{t('Ratio')}</th>
              <th class={thClass}>{t('Up now')}</th>
            </tr>
          </thead>
          <tbody>
            {#each overview.topUploaded as torrent (torrent.id)}
              <tr class="border-t border-border/50">
                <td
                  class={cn(tdClass, 'max-w-sm truncate font-medium text-foreground')}
                  title={torrent.name}
                >
                  {#if detectionIds.get(torrent.id)}
                    <TriangleAlert
                      size={12}
                      class={cn('mr-1 inline', importanceText(detectionIds.get(torrent.id)))}
                    />
                  {/if}
                  {torrent.name}
                </td>
                <td class={tdClass}>
                  <span class="flex items-center gap-1.5">
                    <TrackerBadge
                      tracker={torrent.host}
                      iconUrl={faviconOf(torrent.host)}
                      initial={torrent.host?.charAt(0)?.toUpperCase()}
                    />
                    <span class="text-muted-foreground">{torrent.host}</span>
                  </span>
                </td>
                <td class={cn(tdClass, 'tabular-nums text-stat-upload')}>
                  {formatBytes(torrent.uploaded)}
                </td>
                <td class={cn(tdClass, 'tabular-nums font-semibold', ratioTone(torrent.ratio))}>
                  {torrent.ratio.toFixed(2)}
                </td>
                <td class={cn(tdClass, 'tabular-nums text-stat-upload')}>
                  {formatRate(torrent.currentUp)}
                </td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
  </section>
</div>

{#if request}
  <FixDialog {request} onCancel={() => (request = null)} onConfirm={confirmRequest} />
{/if}
