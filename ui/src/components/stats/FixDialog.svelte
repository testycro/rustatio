<script>
  import { t } from '$lib/i18n/index.js';
  import BaseModal from '../common/BaseModal.svelte';
  import Button from '$lib/components/ui/button.svelte';
  import { cn } from '$lib/core/utils.js';
  import { formatLongDuration } from '$lib/core/format.js';
  import { describePatch } from '$lib/stats/detection.js';
  import { TriangleAlert } from '@lucide/svelte';

  // `request`: { label, fixes, stopping, undoHours, notes }: `fixes` and `stopping` are lists of
  // { instance, patch }. The second one holds
  // the torrents that the fix would stop at once: left alone unless the box is ticked.
  let { request, onCancel, onConfirm } = $props();

  let includeStopping = $state(false);
  // A torrent can be in both lists: its other fixes, and the limit that would stop it
  let count = $derived(
    new Set(
      [...request.fixes, ...(includeStopping ? request.stopping : [])].map(
        entry => entry.instance.id
      )
    ).size
  );

  const byRatio = list => [...list].sort((a, b) => b.instance.ratio - a.instance.ratio);
  const cell = 'px-2 py-1';
</script>

<svelte:window onkeydown={event => event.key === 'Escape' && onCancel()} />

{#snippet torrents(list)}
  <table class="w-full text-xs">
    <thead class="sticky top-0 bg-card">
      <tr class="text-left text-[0.625rem] uppercase tracking-wider text-muted-foreground">
        <th class={cn(cell, 'w-2/5 font-medium')}>{t('Torrent')}</th>
        <th class={cn(cell, 'text-right font-medium')}>{t('Ratio')}</th>
        <th class={cn(cell, 'text-right font-medium')}>{t('Duration')}</th>
        <th class={cn(cell, 'font-medium')}>{t('Changes')}</th>
      </tr>
    </thead>
    <tbody>
      {#each byRatio(list) as { instance, patch } (instance.id)}
        <tr class="border-t border-border/50 align-top">
          <td class={cn(cell, 'max-w-0 truncate')} title={instance.name}>{instance.name}</td>
          <td class={cn(cell, 'text-right tabular-nums text-stat-ratio')}>
            {instance.ratio.toFixed(2)}
          </td>
          <td class={cn(cell, 'whitespace-nowrap text-right tabular-nums')}>
            {formatLongDuration(instance.seconds)}
          </td>
          <td class={cn(cell, 'text-muted-foreground')}>
            {describePatch(instance, patch).join(', ')}
          </td>
        </tr>
      {/each}
    </tbody>
  </table>
{/snippet}

<BaseModal
  open
  onClose={onCancel}
  maxWidthClass="max-w-3xl"
  panelClass="flex max-h-[85vh] flex-col rounded-lg"
  titleId="fix-dialog-title"
>
  <h3 id="fix-dialog-title" class="px-4 pt-4 text-sm font-semibold text-foreground">
    {request.label}
  </h3>
  <div class="min-h-0 flex-1 space-y-3 overflow-y-auto px-4 py-3">
    {#if request.stopping.length > 0}
      <section class="rounded-md border border-stat-danger/40 bg-stat-danger/10 p-2">
        <p class="flex items-start gap-1.5 text-xs font-medium text-stat-danger">
          <TriangleAlert size={14} class="mt-0.5 flex-shrink-0" />
          {t('{count} torrent(s) already past the limit would stop at once.', {
            count: request.stopping.length,
          })}
        </p>
        <div class="mt-1.5 max-h-52 overflow-y-auto rounded-sm bg-card">
          {@render torrents(request.stopping)}
        </div>
        <label class="mt-2 flex cursor-pointer items-center gap-2 text-xs text-foreground">
          <input type="checkbox" bind:checked={includeStopping} />
          {t('Stop these torrents too')}
        </label>
      </section>
    {/if}
    {#if request.fixes.length > 0}
      <section>
        <p class="mb-1 text-xs text-muted-foreground">
          {t('{count} torrent(s) will be updated:', { count: request.fixes.length })}
        </p>
        <div class="max-h-[45vh] overflow-y-auto rounded-md border border-border">
          {@render torrents(request.fixes)}
        </div>
      </section>
    {/if}
  </div>
  {#if request.undoHours || request.notes}
    <ul class="space-y-0.5 border-t border-border px-4 py-2 text-xs text-muted-foreground">
      {#each request.notes ?? [] as note (note)}
        <li>{note}</li>
      {/each}
      {#if request.undoHours}
        <li>
          {t(
            'You can undo this fix for {hours} hours from this page, in this browser. A torrent deleted meanwhile cannot be brought back.',
            { hours: request.undoHours }
          )}
        </li>
      {/if}
    </ul>
  {/if}
  <div class="flex justify-end gap-2 border-t border-border px-4 py-3">
    <Button variant="outline" size="sm" onclick={onCancel}>
      {request.undo ? t('Close') : t('Cancel')}
    </Button>
    <Button size="sm" onclick={() => onConfirm(includeStopping)} disabled={count === 0}>
      {t('Apply to {count} torrent(s)', { count })}
    </Button>
  </div>
</BaseModal>
