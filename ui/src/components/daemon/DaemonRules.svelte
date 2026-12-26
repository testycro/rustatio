<script>
  import { onMount } from 'svelte';
  import { ArrowRight, Plus, Trash2, X } from '@lucide/svelte';
  import { cn } from '$lib/core/utils.js';
  import { daemonJson, daemonRequest } from '$lib/daemon/daemonApi.js';
  import { notify } from '$lib/daemon/feedback.svelte.js';
  import { t } from '$lib/daemon/i18n.svelte.js';
  import {
    ACTIONS,
    CONFIG_KEYS,
    DEFAULT_CONFIG_SUGGESTIONS,
    FIELDS,
    LOGICAL_OPS,
    OPERATORS,
    createCondition,
    createRule,
    isFreeCondition,
    isSimpleAction,
    parseRules,
    serializeRules,
    withCurrent,
  } from '$lib/daemon/rules.js';
  import { btn, btnAdd, btnPrimary, field } from '$lib/daemon/ui.js';
  import DaemonHelp from './DaemonHelp.svelte';
  import DaemonSection from './DaemonSection.svelte';
  import DaemonWorkflow from './DaemonWorkflow.svelte';
  import { blockIcon } from './workflowIcons.js';

  const MODES = ['list', 'graph', 'raw'];
  const MODE_KEY = 'rustatio_daemon_rules_mode';
  function loadMode() {
    try {
      const saved = localStorage.getItem(MODE_KEY);
      return MODES.includes(saved) ? saved : 'list';
    } catch {
      return 'list';
    }
  }

  let open = $state(false);
  let rules = $state([createRule()]);
  let rawText = $state('');
  let mode = $state(loadMode());
  let rawMode = $derived(mode === 'raw');
  let baseline = $state(''); // serialized visual rules right after a load / parse
  // Workflow view: the text it was opened with, the rules it stands for now, and its problems
  let graphSource = $state('');
  let graphKey = $state(0);
  let graphText = $state('');
  let graphBaseline = $state(null);
  let graphIssues = $state([]);
  let loading = $state(true);
  let loadError = $state('');
  let saving = $state(false);

  // True only when the visual editor was really changed. Saving an untouched file
  // keeps it byte for byte (comments and blank lines included).
  let visualDirty = $derived(serializeRules(rules) !== baseline);
  let graphDirty = $derived(graphBaseline !== null && graphText !== graphBaseline);

  /** The rules as the current view shows them (the file itself when nothing was changed). */
  function currentText() {
    if (mode === 'list') return visualDirty ? serializeRules(rules) : rawText;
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

  function resetVisual(text) {
    rules = parseRules(text);
    baseline = serializeRules(rules);
  }

  onMount(async () => {
    try {
      const data = await daemonJson('/rules');
      rawText = data.content || '';
      resetVisual(rawText);
      openGraph(rawText);
    } catch (e) {
      loadError = e?.message || 'error';
    } finally {
      loading = false;
    }
  });

  function setMode(next) {
    if (next === mode) return;
    const text = currentText();
    rawText = text;
    if (next === 'list') resetVisual(text);
    if (next === 'graph') openGraph(text);
    mode = next;
    try {
      localStorage.setItem(MODE_KEY, next);
    } catch {
      // localStorage unavailable
    }
  }

  function addRule() {
    rules.push(createRule());
  }

  function removeRule(id) {
    rules = rules.filter(rule => rule.id !== id);
  }

  function addCondition(rule) {
    rule.conditions.push(createCondition('AND'));
  }

  function removeCondition(rule, id) {
    rule.conditions = rule.conditions.filter(condition => condition.id !== id);
  }

  async function save() {
    if (mode === 'graph' && graphIssues.length) return;
    const content = currentText();

    saving = true;
    try {
      const { ok, data } = await daemonRequest('/rules', { method: 'POST', body: { content } });
      if (ok && data?.success !== false) {
        rawText = content;
        if (mode === 'list') baseline = serializeRules(rules);
        if (mode === 'graph') graphBaseline = graphText;
        notify(t('rule_saved'));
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

<datalist id="daemon-default-config-list">
  {#each DEFAULT_CONFIG_SUGGESTIONS as suggestion (suggestion)}
    <option value={suggestion}></option>
  {/each}
</datalist>

<DaemonSection title={t('rules_title')} bind:open>
  {#if loading}
    <div class="text-xs text-muted-foreground">…</div>
  {:else if loadError}
    <div class="text-xs text-stat-danger">{loadError}</div>
  {:else}
    <p class="mb-2 text-xs text-muted-foreground">{t('rules_desc')}</p>
    <DaemonHelp kind="rules" />

    <div class="mb-2 inline-flex border border-border" role="tablist" aria-label={t('rules_title')}>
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

    {#if mode === 'graph'}
      {#key graphKey}
        <DaemonWorkflow source={graphSource} onchange={onGraphChange} />
      {/key}
    {:else if rawMode}
      <p class="mb-1 text-xs text-primary">{t('raw_hint')}</p>
      <textarea
        bind:value={rawText}
        spellcheck="false"
        rows="14"
        class="{field} h-auto w-full resize-y py-1.5 font-mono leading-relaxed"></textarea>
    {:else}
      <div class="space-y-2">
        {#each rules as rule, ruleIndex (rule.id)}
          {@const simple = isSimpleAction(rule.action)}
          {@const Icon = blockIcon({ kind: 'action', action: rule.action })}
          <div class="dm-rule dm-act-{rule.action} border border-border">
            <div class="wf-head">
              <span class="wf-chip"><Icon size={13} aria-hidden="true" /></span>
              <strong class="truncate">{rule.action}</strong>
              <span class="wf-badge">{t('wf_rule_n', { n: ruleIndex + 1 })}</span>
              <button
                type="button"
                class="ml-auto p-1 text-muted-foreground transition-colors hover:text-stat-danger cursor-pointer"
                onclick={() => removeRule(rule.id)}
                title={t('btn_del_rule')}
                aria-label={t('btn_del_rule')}
              >
                <Trash2 size={13} />
              </button>
            </div>
            <div class="wf-body flex flex-wrap items-stretch gap-x-3 gap-y-2">
              <!-- 1. Conditions -->
              <div class="flex min-w-[18rem] flex-[2] flex-col gap-1">
                <div class="flex items-center gap-2">
                  <span class={blockTitle}>{t('rule_cond')}</span>
                  <button type="button" class={btnAdd} onclick={() => addCondition(rule)}>
                    <Plus size={11} />
                    {t('btn_add_cond')}
                  </button>
                </div>
                {#each rule.conditions as condition, index (condition.id)}
                  <div class="flex flex-wrap items-center gap-1">
                    {#if index > 0}
                      <select
                        bind:value={condition.logOp}
                        class="{field} dm-op {rule.conditions.length > 1
                          ? 'wf-tone-and'
                          : 'wf-tone-cond'}"
                      >
                        {#each LOGICAL_OPS as op (op)}
                          <option value={op}>{op}</option>
                        {/each}
                      </select>
                    {/if}
                    <select bind:value={condition.field} class="{field} min-w-0 flex-1">
                      {#each withCurrent(FIELDS, condition.field) as name (name)}
                        <option value={name}>{name}</option>
                      {/each}
                    </select>
                    {#if !isFreeCondition(condition)}
                      <select
                        bind:value={condition.op}
                        class="{field} dm-op {rule.conditions.length > 1
                          ? 'wf-tone-and'
                          : 'wf-tone-cond'}"
                      >
                        {#each OPERATORS as op (op)}
                          <option value={op}>{op}</option>
                        {/each}
                      </select>
                      <input
                        type="text"
                        bind:value={condition.val}
                        placeholder={condition.op === ':' ? t('ph_ex') : t('ph_val_only')}
                        class="{field} w-40"
                      />
                    {/if}
                    {#if index > 0}
                      <button
                        type="button"
                        class="p-1 text-muted-foreground transition-colors hover:text-stat-danger cursor-pointer"
                        onclick={() => removeCondition(rule, condition.id)}
                        title={t('btn_del')}
                        aria-label={t('btn_del')}
                      >
                        <X size={12} />
                      </button>
                    {/if}
                  </div>
                {/each}
              </div>

              <ArrowRight size={14} class="dm-arrow hidden flex-shrink-0 self-center lg:block" />

              <!-- 2. Action -->
              <div class="flex min-w-[9rem] flex-col gap-1">
                <span class={blockTitle}>{t('rule_act')}</span>
                <select
                  bind:value={rule.action}
                  class="{field} dm-tone dm-act-{rule.action} font-semibold uppercase"
                >
                  {#each withCurrent(ACTIONS, rule.action) as action (action)}
                    <option value={action}>{action}</option>
                  {/each}
                </select>
              </div>

              <ArrowRight
                size={14}
                class={cn(
                  'dm-arrow hidden flex-shrink-0 self-center lg:block',
                  simple && 'opacity-40'
                )}
              />

              <!-- 3. Parameters -->
              <div class={cn('flex min-w-[16rem] flex-[2] flex-col gap-1', simple && 'opacity-50')}>
                <span class={blockTitle}>{t('rule_param')}</span>
                {#if simple}
                  <span class="text-xs italic text-muted-foreground">{t('no_params')}</span>
                {:else if rule.action === 'update'}
                  <div class="flex items-center gap-1.5">
                    <select bind:value={rule.conf} class="{field} min-w-0 flex-1">
                      {#each withCurrent(CONFIG_KEYS, rule.conf) as key (key)}
                        <option value={key}>{key}</option>
                      {/each}
                    </select>
                    <span class="font-bold text-muted-foreground">=</span>
                    <input
                      type="text"
                      list="daemon-default-config-list"
                      bind:value={rule.value}
                      placeholder={t('ph_val')}
                      class="{field} w-44"
                    />
                  </div>
                {:else}
                  <input
                    type="text"
                    bind:value={rule.text}
                    placeholder={t('ph_param')}
                    class="{field} w-full"
                  />
                {/if}
              </div>
            </div>
          </div>
        {/each}
      </div>
    {/if}

    <div class="mt-2 flex flex-wrap items-center gap-2">
      {#if mode === 'list'}
        <button type="button" class={btn} onclick={addRule}>
          <Plus size={11} />
          {t('btn_add_rule')}
        </button>
      {/if}
      <button
        type="button"
        class="{btnPrimary} ml-auto"
        disabled={saving || (mode === 'graph' && graphIssues.length > 0)}
        title={mode === 'graph' && graphIssues.length
          ? t('wf_issues', { n: graphIssues.length })
          : undefined}
        onclick={save}
      >
        {t('btn_save_rules')}
      </button>
    </div>
  {/if}
</DaemonSection>
