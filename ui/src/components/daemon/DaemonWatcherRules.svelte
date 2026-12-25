<script>
  import { onMount } from 'svelte';
  import { Plus, Trash2, X } from '@lucide/svelte';
  import { cn } from '$lib/core/utils.js';
  import { daemonJson, daemonRequest } from '$lib/daemon/daemonApi.js';
  import { notify } from '$lib/daemon/feedback.svelte.js';
  import { t } from '$lib/daemon/i18n.svelte.js';
  import { withCurrent } from '$lib/daemon/rules.js';
  import {
    WATCH_ACTIONS,
    WATCH_FIELDS,
    WATCH_LEVELS,
    WATCH_OPERATORS,
    createWatchCondition,
    createWatchRule,
    parseWatchRules,
    serializeWatchRules,
  } from '$lib/daemon/watchRules.js';
  import { btn, btnAdd, btnPrimary, field } from '$lib/daemon/ui.js';
  import DaemonHelp from './DaemonHelp.svelte';
  import DaemonWorkflow from './DaemonWorkflow.svelte';
  import { blockIcon } from './workflowIcons.js';

  const MODES = ['list', 'graph', 'raw'];
  const MODE_KEY = 'rustatio_daemon_watcher_rules_mode';
  function loadMode() {
    try {
      const saved = localStorage.getItem(MODE_KEY);
      return MODES.includes(saved) ? saved : 'list';
    } catch {
      return 'list';
    }
  }

  let rules = $state([]);
  let rawText = $state('');
  let mode = $state(loadMode());
  let rawMode = $derived(mode === 'raw');
  // Workflow view: the text it was opened with, the rules it stands for now, and its problems
  let graphSource = $state('');
  let graphKey = $state(0);
  let graphText = $state('');
  let graphBaseline = $state(null);
  let graphIssues = $state([]);
  let baseline = $state('');
  let problems = $state([]);
  let loading = $state(true);
  let loadError = $state('');
  let saving = $state(false);

  // Saving an untouched list keeps the file byte for byte (comments included)
  let dirty = $derived(serializeWatchRules(rules) !== baseline);
  let graphDirty = $derived(graphBaseline !== null && graphText !== graphBaseline);

  function resetList(text) {
    rules = parseWatchRules(text);
    baseline = serializeWatchRules(rules);
  }

  onMount(async () => {
    try {
      const data = await daemonJson('/watcher/rules');
      rawText = data.content || '';
      problems = data.problems ?? [];
      resetList(rawText);
      openGraph(rawText);
    } catch (e) {
      loadError = e?.message || 'error';
    } finally {
      loading = false;
    }
  });

  /** The rules as the current view shows them (the file itself when nothing was changed). */
  function currentText() {
    if (mode === 'list') return dirty ? serializeWatchRules(rules) : rawText;
    if (mode === 'graph') return graphDirty ? graphText : rawText;
    return rawText;
  }

  function openGraph(text) {
    graphSource = text;
    graphBaseline = null;
    graphIssues = [];
    graphKey++;
  }

  function onGraphChange({ text, issues }) {
    graphText = text;
    graphIssues = issues;
    if (graphBaseline === null) graphBaseline = text;
  }

  function setMode(next) {
    if (next === mode) return;
    const text = currentText();
    rawText = text;
    if (next === 'list') resetList(text);
    if (next === 'graph') openGraph(text);
    mode = next;
    try {
      localStorage.setItem(MODE_KEY, next);
    } catch {
      // localStorage unavailable
    }
  }

  async function save() {
    if (mode === 'graph' && graphIssues.length) return;
    const content = currentText();
    saving = true;
    try {
      const { ok, data } = await daemonRequest('/watcher/rules', {
        method: 'POST',
        body: { content },
      });
      if (ok && data?.success !== false) {
        rawText = content;
        problems = data?.problems ?? [];
        if (mode === 'list') baseline = serializeWatchRules(rules);
        if (mode === 'graph') graphBaseline = graphText;
        notify(problems.length ? t('wr_saved_problems', { n: problems.length }) : t('wr_saved'));
      } else {
        notify(`${t('rule_save_err')}${data?.error ? ` (${data.error})` : ''}`, 'error');
      }
    } catch (e) {
      notify(`${t('rule_save_err')} (${e?.message})`, 'error');
    } finally {
      saving = false;
    }
  }

  const blockTitle =
    'text-[0.6875rem] font-semibold uppercase tracking-wider text-muted-foreground';
</script>

<datalist id="daemon-watch-levels">
  {#each WATCH_LEVELS as level (level)}
    <option value={level}></option>
  {/each}
</datalist>

<div class="mt-3 border-t border-border pt-3">
  <div class="mb-1 flex flex-wrap items-center gap-2">
    <span class={blockTitle}>{t('wr_title')}</span>
  </div>
  <p class="mb-2 text-xs text-muted-foreground">{t('wr_desc')}</p>
  <DaemonHelp kind="watcher" />

  <div class="mb-2 inline-flex border border-border" role="tablist" aria-label={t('wr_title')}>
    {#each MODES as name (name)}
      <button
        type="button"
        role="tab"
        aria-selected={mode === name}
        class={cn(
          'h-7 px-3 text-xs transition-colors cursor-pointer',
          mode === name
            ? 'bg-primary font-medium text-primary-foreground'
            : 'text-muted-foreground hover:bg-muted hover:text-foreground'
        )}
        onclick={() => setMode(name)}
      >
        {t(`mode_${name}`)}
      </button>
    {/each}
  </div>

  {#if loading}
    <div class="text-xs text-muted-foreground">…</div>
  {:else if loadError}
    <div class="text-xs text-stat-danger">{loadError}</div>
  {:else}
    {#if problems.length}
      <div class="mb-2 border border-stat-danger/40 bg-stat-danger/10 px-2 py-1 text-xs">
        {#each problems as problem, index (index)}
          <div>
            <span class="font-mono">{problem.line}</span>
            <span class="text-stat-danger"> — {problem.error}</span>
          </div>
        {/each}
      </div>
    {/if}

    {#if mode === 'graph'}
      {#key graphKey}
        <DaemonWorkflow source={graphSource} onchange={onGraphChange} profile="watcher" />
      {/key}
    {:else if rawMode}
      <p class="mb-1 text-xs text-primary">{t('wr_raw_hint')}</p>
      <textarea
        bind:value={rawText}
        spellcheck="false"
        rows="8"
        class="{field} h-auto w-full resize-y py-1.5 font-mono leading-relaxed"></textarea>
    {:else}
      <div class="space-y-2">
        {#if rules.length === 0}
          <div class="text-xs italic text-muted-foreground">{t('wr_empty')}</div>
        {/if}
        {#each rules as rule, ruleIndex (rule.id)}
          {@const Icon = blockIcon({ kind: 'action', action: rule.action })}
          <div class="dm-rule dm-act-{rule.action} border border-border">
            <div class="wf-head">
              <span class="wf-chip"><Icon size={13} aria-hidden="true" /></span>
              <strong class="truncate">{rule.action}</strong>
              <span class="wf-badge">{t('wf_rule_n', { n: ruleIndex + 1 })}</span>
              <button
                type="button"
                class="ml-auto p-1 text-muted-foreground transition-colors hover:text-stat-danger cursor-pointer"
                onclick={() => (rules = rules.filter(r => r.id !== rule.id))}
                title={t('btn_del_rule')}
                aria-label={t('btn_del_rule')}
              >
                <Trash2 size={13} />
              </button>
            </div>
            <div class="wf-body flex flex-wrap items-stretch gap-x-3 gap-y-2">
              <!-- 1. Detection -->
              <div class="flex min-w-[18rem] flex-[2] flex-col gap-1">
                <div class="flex items-center gap-2">
                  <span class={blockTitle}>{t('wr_detect')}</span>
                  {#if !rule.raw}
                    <button
                      type="button"
                      class={btnAdd}
                      onclick={() => rule.conditions.push(createWatchCondition())}
                    >
                      <Plus size={11} />
                      {t('btn_add_cond')}
                    </button>
                  {/if}
                </div>
                {#if rule.raw}
                  <input type="text" bind:value={rule.raw} class="{field} w-full font-mono" />
                {:else}
                  {#each rule.conditions as condition, index (condition.id)}
                    <div class="flex flex-wrap items-center gap-1">
                      {#if index > 0}
                        <span class="dm-op wf-tone-and px-1 text-xs">AND</span>
                      {/if}
                      <select bind:value={condition.field} class="{field} min-w-[8.5rem] flex-1">
                        {#each withCurrent(WATCH_FIELDS, condition.field) as name (name)}
                          <option value={name}>{name}</option>
                        {/each}
                      </select>
                      <select
                        bind:value={condition.op}
                        class="{field} dm-op {rule.conditions.length > 1
                          ? 'wf-tone-and'
                          : 'wf-tone-cond'}"
                      >
                        {#each withCurrent(WATCH_OPERATORS, condition.op) as op (op)}
                          <option value={op}>{op === '~' ? t('wr_contains') : op}</option>
                        {/each}
                      </select>
                      <!-- The value and its delete button wrap together -->
                      <div class="flex min-w-[10rem] flex-1 items-center gap-1">
                        <input
                          type="text"
                          bind:value={condition.val}
                          list={condition.field === 'log.level' ? 'daemon-watch-levels' : undefined}
                          placeholder={t('wr_ph_text')}
                          class="{field} min-w-[4rem] flex-1"
                        />
                        {#if rule.conditions.length > 1}
                          <button
                            type="button"
                            class="p-1 text-muted-foreground transition-colors hover:text-stat-danger cursor-pointer"
                            onclick={() =>
                              (rule.conditions = rule.conditions.filter(
                                c => c.id !== condition.id
                              ))}
                            title={t('btn_del')}
                            aria-label={t('btn_del')}
                          >
                            <X size={12} />
                          </button>
                        {/if}
                      </div>
                    </div>
                  {/each}
                {/if}
              </div>

              <!-- 2. Strikes -->
              <div class="flex min-w-[14rem] flex-col gap-1">
                <span class={blockTitle}>{t('wr_strikes')}</span>
                <div class="flex items-center gap-1">
                  <input
                    type="number"
                    min="1"
                    bind:value={rule.strikes}
                    title={t('wr_strikes_hint')}
                    class="{field} w-20"
                  />
                  <span class="text-xs text-muted-foreground">{t('wr_within')}</span>
                  <input
                    type="text"
                    bind:value={rule.window}
                    title={t('wr_window_hint')}
                    class="{field} w-20"
                  />
                </div>
              </div>

              <!-- 3. Action -->
              <div class="flex min-w-[16rem] flex-[1.5] flex-col gap-1">
                <span class={blockTitle}>{t('rule_act')}</span>
                <div class="flex flex-wrap items-center gap-1">
                  <select
                    bind:value={rule.action}
                    class="{field} dm-tone dm-act-{rule.action} font-semibold uppercase"
                  >
                    {#each withCurrent(WATCH_ACTIONS, rule.action) as action (action)}
                      <option value={action}>{action}</option>
                    {/each}
                  </select>
                  <input
                    type="text"
                    bind:value={rule.tags}
                    placeholder={rule.action === 'addtags' ? t('wr_ph_tags') : 'Err {time}'}
                    title={t('wr_tags_hint')}
                    class="{field} min-w-0 flex-1"
                  />
                </div>
                <div class="flex items-center gap-1">
                  <span class="text-xs text-muted-foreground">{t('wr_for')}</span>
                  <input
                    type="text"
                    bind:value={rule.duration}
                    title={t('wr_duration_hint')}
                    class="{field} w-24"
                  />
                </div>
                <div class="flex items-center gap-1">
                  <span class="text-xs text-muted-foreground">{t('wr_announce')}</span>
                  <input
                    type="text"
                    bind:value={rule.announce}
                    title={t('wr_announce_hint')}
                    class="{field} w-24"
                  />
                </div>
              </div>

              <!-- 4. Announce keywords -->
              <div class="flex min-w-[14rem] flex-1 flex-col gap-1">
                <span class={blockTitle}>{t('wr_keywords')}</span>
                <div class="flex items-center gap-1">
                  <span class="w-16 shrink-0 text-xs text-muted-foreground">
                    {t('wr_announce_on')}
                  </span>
                  <input
                    type="text"
                    bind:value={rule.announce_on}
                    placeholder={t('wr_none')}
                    title={t('wr_announce_on_hint')}
                    class="{field} min-w-0 flex-1 font-mono"
                  />
                </div>
                <div class="flex items-center gap-1">
                  <span class="w-16 shrink-0 text-xs text-muted-foreground">
                    {t('wr_reset_on')}
                  </span>
                  <input
                    type="text"
                    bind:value={rule.reset_on}
                    placeholder={t('wr_none')}
                    title={t('wr_reset_on_hint')}
                    class="{field} min-w-0 flex-1 font-mono"
                  />
                </div>
              </div>
            </div>
          </div>
        {/each}
      </div>
    {/if}

    <div class="mt-2 flex flex-wrap items-center gap-2">
      {#if mode === 'list'}
        <button type="button" class={btn} onclick={() => rules.push(createWatchRule())}>
          <Plus size={11} />
          {t('btn_add_rule')}
        </button>
      {/if}
      <button
        type="button"
        class={cn(btnPrimary, 'ml-auto')}
        disabled={saving || (mode === 'graph' && graphIssues.length > 0)}
        title={mode === 'graph' && graphIssues.length
          ? t('wf_issues', { n: graphIssues.length })
          : undefined}
        onclick={save}
      >
        {t('wr_save')}
      </button>
    </div>
  {/if}
</div>
