<script>
  import { summarizePreset } from '$lib/presets/presetSummary.js';

  let { settings, definitions = [] } = $props();

  let groups = $derived(summarizePreset(settings, definitions));
</script>

<div class="mb-2 columns-1 gap-2 sm:columns-2">
  {#each groups as group (group.id)}
    <section class="mb-2 break-inside-avoid border border-border bg-background px-2 py-1.5">
      <h4 class="mb-1 text-[0.5625rem] font-semibold uppercase tracking-[0.14em] text-primary">
        {group.title}
      </h4>
      <dl class="space-y-0.5 text-[0.6875rem]">
        {#each group.rows as row (row.key)}
          <div class="flex items-baseline justify-between gap-3">
            <dt class="text-muted-foreground">{row.label}</dt>
            <dd class="max-w-[60%] shrink-0 break-words text-right font-medium text-foreground">
              {row.value}
            </dd>
          </div>
        {/each}
      </dl>
    </section>
  {/each}
</div>
