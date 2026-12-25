<script>
  // One block of the workflow view of the daemon rules (see lib/daemon/workflow.js).
  import { getContext } from 'svelte';
  import { Handle, Position } from '@xyflow/svelte';
  import { t } from '$lib/daemon/i18n.svelte.js';
  import { assignmentOf, formatAtom } from '$lib/daemon/workflow.js';
  import { blockIcon, toneClass } from './workflowIcons.js';

  const SHOWN = 3; // comparisons of a group shown on its block

  let { id, data, selected } = $props();
  const workflow = getContext('daemonWorkflow');

  let Icon = $derived(blockIcon(data));
  let issue = $derived(workflow.issue(id));
  let order = $derived(workflow.order(id));
  let group = $derived(data.kind === 'and' || data.kind === 'or');
  let param = $derived(
    data.kind === 'action' ? (workflow.summary ? workflow.summary(data) : assignmentOf(data)) : ''
  );
  // Full text on hover: long comparisons are cut, and a group only shows the first ones
  let full = $derived.by(() => {
    if (data.kind === 'cond') return formatAtom(data.atom);
    if (group) return data.items.map(formatAtom).join(`\n${data.kind === 'and' ? 'AND' : 'OR'} `);
    return data.kind === 'expr' ? data.text : param;
  });
</script>

{#snippet comparison(atom)}
  <div class="wf-atom">
    <span class="wf-atom-field">{atom.field}</span>
    <span class="wf-atom-op">{atom.op}</span>
    <span class="wf-atom-val">{atom.val}</span>
  </div>
{/snippet}

<div
  class="wf-block wf-{data.kind} {toneClass(data)}"
  class:wf-selected={selected}
  class:wf-issue={!!issue}
  title={(issue ? t(issue) : full) || undefined}
>
  {#if data.kind !== 'start'}
    <Handle type="target" position={Position.Left} class="wf-handle" />
  {/if}

  <div class="wf-head">
    <span class="wf-chip"><Icon size={13} aria-hidden="true" /></span>
    {#if data.kind === 'start'}
      <strong class="truncate">{t(workflow.start ?? 'wf_start')}</strong>
    {:else if data.kind === 'cond'}
      <strong class="truncate">{t('wf_cond')}</strong>
    {:else if group}
      <strong>{data.kind === 'and' ? 'AND' : 'OR'}</strong>
      <span class="wf-badge ml-auto">{data.items.length}</span>
    {:else if data.kind === 'expr'}
      <strong class="truncate">{t('wf_expr')}</strong>
    {:else}
      <strong class="truncate">{data.action}</strong>
      {#if order}
        <span class="wf-badge ml-auto">{t('wf_rule_n', { n: order })}</span>
      {/if}
    {/if}
  </div>

  {#if data.kind === 'cond'}
    <div class="wf-body">{@render comparison(data.atom)}</div>
  {:else if group}
    <div class="wf-body">
      {#each data.items.slice(0, SHOWN) as atom, i (i)}
        {@render comparison(atom)}
      {/each}
      {#if data.items.length > SHOWN}
        <div class="wf-more">+{data.items.length - SHOWN}</div>
      {/if}
    </div>
  {:else if data.kind === 'expr'}
    <div class="wf-body"><div class="line-clamp-3 break-words">{data.text || '…'}</div></div>
  {:else if param}
    <div class="wf-body"><div class="truncate">{param}</div></div>
  {/if}

  {#if data.kind !== 'action'}
    <Handle type="source" position={Position.Right} class="wf-handle" />
  {/if}
</div>
