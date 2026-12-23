<script>
  import { t } from '$lib/i18n/index.js';
  import { onMount } from 'svelte';
  import Button from '$lib/components/ui/button.svelte';
  import { cn } from '$lib/core/utils.js';
  import { daemonRequest } from '$lib/daemon/daemonApi.js';
  import {
    describeExample,
    describeFinding,
    describePath,
    describePreview,
    describeThresholds,
  } from '$lib/stats/ruleCheck.js';
  import { ChevronRight, CircleCheck, Info, RefreshCw, TriangleAlert } from '@lucide/svelte';

  // Prototype: conflicts and inconsistencies of the daemon rules. Read only.
  let result = $state.raw(null);
  let error = $state('');
  let loading = $state(false);
  // No daemon in this installation: nothing to show
  let absent = $state(false);

  async function load() {
    if (loading) return;
    loading = true;
    try {
      const { ok, status, data } = await daemonRequest('/rules/check');
      absent = status === 404 || status === 503;
      if (ok && data?.report) {
        result = data;
        error = '';
      } else {
        error = data?.error || `HTTP ${status}`;
      }
    } catch (failure) {
      error = failure?.message || String(failure);
    } finally {
      loading = false;
    }
  }

  onMount(load);

  let ruleText = $derived(new Map(result?.report.rules.map(rule => [rule.number, rule.text])));
  let findings = $derived(result?.report.findings ?? []);
  let problems = $derived(findings.filter(({ severity }) => severity !== 'info').length);
  let preview = $derived(describePreview(result?.preview?.sure));
  let possible = $derived(describePreview(result?.preview?.possible));
  let thresholds = $derived(describeThresholds(result?.thresholds));

  const tone = {
    error: 'text-stat-danger',
    warning: 'text-stat-ratio',
    info: 'text-muted-foreground',
  };
  const label = { error: t('Error'), warning: t('Warning'), info: t('Good to know') };
  // Each rule once, in the order it acts
  const linesOf = finding =>
    [...new Set([...finding.rules, ...finding.steps])].sort((a, b) => a - b);
</script>

{#snippet actions(list)}
  {#each list as item, index (item.action)}
    <span
      class={cn('mr-1', item.action === 'delete' && 'font-medium text-stat-danger')}
      title={item.names.join('\n') + (item.count > item.names.length ? '\n…' : '')}
    >
      {item.text}{index < list.length - 1 ? ',' : '.'}
    </span>
  {/each}
{/snippet}

{#if !absent && (result || error)}
  <section class="border border-border bg-card">
    <div
      class="flex flex-wrap items-center justify-between gap-2 border-b border-border px-3 py-2 text-xs"
    >
      <h2
        class="flex items-center gap-2 text-[0.6875rem] font-semibold uppercase tracking-[0.16em] text-muted-foreground"
      >
        {t('Daemon rules')}
        <span class="rounded-sm border border-border px-1.5 text-[0.625rem] normal-case">
          {t('Prototype')}
        </span>
      </h2>
      <Button variant="outline" size="sm" onclick={load} disabled={loading}>
        <RefreshCw size={12} class={cn(loading && 'animate-spin')} />
        {t('Check again')}
      </Button>
    </div>

    {#if error}
      <p class="px-3 py-2 text-xs text-stat-danger">{error}</p>
    {/if}

    {#if result}
      <div class="space-y-1 border-b border-border px-3 py-2 text-xs">
        <p class={cn('flex items-center gap-1.5', problems === 0 && 'text-stat-upload')}>
          {#if problems === 0}
            <CircleCheck size={14} />
            {t('No conflict found in {count} rules.', { count: result.report.rules.length })}
          {:else}
            <TriangleAlert size={14} class="text-stat-ratio" />
            {t('{problems} problem(s) found in {count} rules.', {
              problems,
              count: result.report.rules.length,
            })}
          {/if}
        </p>
        <p class="text-[0.6875rem] text-muted-foreground">
          {result.report.complete
            ? t(
                'Every mix of state, peers, ratio, settings and tags that your rules look at was tried ({count}), including tags added or removed by hand. No torrent is changed.',
                {
                  count: result.report.situations.toLocaleString(),
                }
              )
            : t(
                'Too many combinations to try them all: {count} were tried, some conflicts may be missing. No torrent is changed.',
                { count: result.report.situations.toLocaleString() }
              )}
        </p>
        {#if result.stale_defaults.length > 0}
          <p class="text-stat-ratio">
            {t(
              'The default settings used by the rules have changed ({keys}): restart the daemon to apply them.',
              { keys: result.stale_defaults.join(', ') }
            )}
          </p>
        {/if}
        <p>
          <span class="text-muted-foreground">
            {result.running && !result.dry_run
              ? t('At the next cycle, the rules would:')
              : t('The daemon is not acting now. If it were, the rules would:')}
          </span>
          {@render actions(preview)}
          {#if preview.length === 0}
            {t('change nothing.')}
          {/if}
        </p>
        {#if possible.length > 0}
          <p>
            <span class="text-muted-foreground">
              {t('And maybe, depending on a threshold not drawn yet:')}
            </span>
            {@render actions(possible)}
          </p>
        {/if}
        {#if thresholds.length > 0}
          <div class="text-[0.6875rem] text-muted-foreground">
            <p>
              {t(
                'Random thresholds: each range is drawn once, then kept until the rule acts. Until the value goes above it, nothing happens.'
              )}
            </p>
            <ul>
              {#each thresholds as threshold (threshold.range + threshold.rules)}
                <li>
                  {t('Rule {rules}:', { rules: threshold.rules })}
                  <code>{threshold.range}</code> →
                  <span class="font-medium text-foreground">
                    {threshold.value || t('not drawn yet')}
                  </span>
                </li>
              {/each}
            </ul>
          </div>
        {/if}
      </div>

      <div class="divide-y divide-border">
        {#each findings as finding, index (index)}
          {@const text = describeFinding(finding)}
          {@const path = describePath(finding)}
          <details class="group px-3 py-2 text-xs">
            <summary class="flex cursor-pointer list-none items-start gap-2">
              <ChevronRight
                size={12}
                class="mt-0.5 flex-shrink-0 text-muted-foreground transition-transform group-open:rotate-90"
              />
              {#if finding.severity === 'info'}
                <Info size={14} class="flex-shrink-0 text-muted-foreground" />
              {:else}
                <TriangleAlert size={14} class={cn('flex-shrink-0', tone[finding.severity])} />
              {/if}
              <span class="flex-1 text-foreground">{text.title}</span>
              <span class={cn('whitespace-nowrap', tone[finding.severity])}>
                {label[finding.severity]}
              </span>
            </summary>
            <div class="mt-1.5 space-y-1.5 pl-5">
              <p class="text-muted-foreground">{text.help}</p>
              <ul class="space-y-0.5 overflow-x-auto rounded-md bg-muted/40 px-2 py-1.5 font-mono">
                {#each linesOf(finding) as number (number)}
                  <li class="whitespace-nowrap">
                    <span class="text-muted-foreground">{number}.</span>
                    {ruleText.get(number)}
                  </li>
                {/each}
                {#if finding.values.line}
                  <li class="whitespace-nowrap">{finding.values.line}</li>
                {/if}
              </ul>
              {#if path.length > 0}
                <div>
                  <p class="text-muted-foreground">
                    {t('How it happens, starting from a torrent without any tag:')}
                  </p>
                  <ol class="ml-4 list-decimal space-y-0.5">
                    {#each path as moment, step (step)}
                      <li>
                        {#each moment.seen as part (part)}
                          <code class="mr-1 inline-block rounded-sm bg-muted/40 px-1">{part}</code>
                        {/each}
                        {t('→ rules {rules} act, tags: {tags}', {
                          rules: moment.rules,
                          tags: moment.tags,
                        })}
                      </li>
                    {/each}
                  </ol>
                </div>
              {/if}
              {#if finding.example.length > 0}
                <p>
                  <span class="text-muted-foreground">{t('Example of torrent:')}</span>
                  {#each describeExample(finding.example) as part (part)}
                    <code class="mr-1 inline-block rounded-sm bg-muted/40 px-1">{part}</code>
                  {/each}
                </p>
              {/if}
              {#if finding.steps.length > 1}
                <p>
                  <span class="text-muted-foreground">{t('Rules applied, in order:')}</span>
                  {finding.steps.join(' → ')}
                </p>
              {/if}
              {#if finding.fixes?.length > 0}
                <div>
                  <p class="text-muted-foreground">
                    {t('To solve it, choose which rule gives way (each change was checked):')}
                  </p>
                  <ul class="space-y-1">
                    {#each finding.fixes as fix (fix.rule)}
                      <li>
                        {t('Rule {rule} gives way. Replace it with:', { rule: fix.rule })}
                        <code
                          class="mt-0.5 block overflow-x-auto whitespace-nowrap rounded-md bg-muted/40 px-2 py-1 select-all"
                        >
                          {fix.text}
                        </code>
                      </li>
                    {/each}
                  </ul>
                </div>
              {/if}
            </div>
          </details>
        {/each}
      </div>
    {/if}
  </section>
{/if}
