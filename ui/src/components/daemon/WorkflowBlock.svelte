<script>
  // One block of the workflow view of the daemon rules (see lib/daemon/workflow.js).
  import { getContext } from 'svelte';
  import { Handle, Position } from '@xyflow/svelte';
  import { t } from '$lib/daemon/i18n.svelte.js';
  import { assignmentOf, formatAtom } from '$lib/daemon/workflow.js';
  import { blockIcon } from './workflowIcons.js';

  let { id, data, selected } = $props();
  const workflow = getContext('daemonWorkflow');

  let Icon = $derived(blockIcon(data));
  let issue = $derived(workflow.issue(id));
  let order = $derived(workflow.order(id));
  let group = $derived(data.kind === 'and' || data.kind === 'or');
  let param = $derived(
    data.kind === 'action' ? (workflow.summary ? workflow.summary(data) : assignmentOf(data)) : ''
  );
</script>

<div
  class="wf-block wf-{data.kind} {data.kind === 'action' ? `dm-act-${data.action}` : ''}"
  class:wf-selected={selected}
  class:wf-issue={!!issue}
  title={issue ? t(issue) : undefined}
>
  {#if data.kind !== 'start'}
    <Handle type="target" position={Position.Left} class="wf-handle" />
  {/if}

  <div class="flex min-w-0 items-start gap-2">
    <Icon size={15} class="mt-0.5 shrink-0" aria-hidden="true" />
    <div class="min-w-0 flex-1">
      {#if data.kind === 'start'}
        <strong>{t(workflow.start ?? 'wf_start')}</strong>
      {:else if data.kind === 'cond'}
        <div class="wf-text">{formatAtom(data.atom)}</div>
      {:else if group}
        <strong class="text-[0.6875rem] uppercase tracking-wider">
          {data.kind === 'and' ? 'AND' : 'OR'} · {data.items.length}
        </strong>
        {#each data.items.slice(0, 3) as atom, i (i)}
          <div class="wf-text truncate">{formatAtom(atom)}</div>
        {/each}
        {#if data.items.length > 3}
          <div class="text-[0.6875rem] opacity-70">+{data.items.length - 3}</div>
        {/if}
      {:else if data.kind === 'expr'}
        <strong class="text-[0.6875rem] uppercase tracking-wider">{t('wf_expr')}</strong>
        <div class="wf-text line-clamp-3">{data.text || '…'}</div>
      {:else}
        <div class="flex items-center gap-2">
          <strong class="uppercase">{data.action}</strong>
          {#if order}
            <span class="wf-order ml-auto">{t('wf_rule_n', { n: order })}</span>
          {/if}
        </div>
        {#if param}<div class="wf-text truncate">{param}</div>{/if}
      {/if}
    </div>
  </div>

  {#if data.kind !== 'action'}
    <Handle type="source" position={Position.Right} class="wf-handle" />
  {/if}
</div>
