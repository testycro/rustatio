<script>
  // Collapsible help of a rules editor. `kind`: 'rules' (daemon) or 'watcher'. Closed by default.
  import { ChevronDown, ChevronRight, CircleHelp } from '@lucide/svelte';
  import { t } from '$lib/daemon/i18n.svelte.js';

  let { kind = 'rules' } = $props();
  let open = $state(false);

  // Examples are rules of the files themselves: not translated
  const EXAMPLES = {
    rules: [
      'stats.seeders <= 2 AND tags != P | addtags | P',
      'tags = P AND config.upload_rate > 0 | update | config.upload_rate = 0',
      'stats.state: Stopped AND tags = end | delete | instance,watchfile,archive',
    ],
    watcher: [
      'log.level ~ WARN AND log.announcing = true | pause | Err {time} | strikes=3 window=1h duration=1h announce=130 announce_on=announcing reset_on=complete/successfully',
      'log.message ~ "no route" | addtags | NET {time} | strikes=5 window=30min duration=2h announce=130 announce_on="" reset_on=""',
    ],
  };
  const SECTIONS = {
    rules: [
      ['help_how_t', 'help_r_how'],
      ['help_cond_t', 'help_r_cond'],
      ['help_act_t', 'help_r_act'],
      ['help_view_t', 'help_r_view'],
    ],
    watcher: [
      ['help_how_t', 'help_w_how'],
      ['help_cond_t', 'help_w_cond'],
      ['help_act_t', 'help_w_act'],
      ['help_opt_t', 'help_w_opt'],
      ['help_view_t', 'help_w_view'],
    ],
  };
</script>

<div class="mb-2 border border-border bg-muted/30">
  <button
    type="button"
    class="flex w-full items-center gap-1.5 px-2 py-1 text-left text-xs font-medium text-muted-foreground hover:text-foreground cursor-pointer"
    aria-expanded={open}
    onclick={() => (open = !open)}
  >
    {#if open}<ChevronDown size={12} />{:else}<ChevronRight size={12} />{/if}
    <CircleHelp size={12} />
    {t('help_toggle')}
  </button>

  {#if open}
    <div class="space-y-3 border-t border-border px-3 py-2 text-xs leading-relaxed">
      {#each SECTIONS[kind] as [title, body] (body)}
        <section>
          <h4 class="mb-0.5 text-[0.6875rem] font-semibold uppercase tracking-wider text-primary">
            {t(title)}
          </h4>
          <p class="whitespace-pre-line text-muted-foreground">{t(body)}</p>
        </section>
      {/each}
      <section>
        <h4 class="mb-0.5 text-[0.6875rem] font-semibold uppercase tracking-wider text-primary">
          {t('help_ex')}
        </h4>
        <pre
          class="overflow-x-auto whitespace-pre-wrap break-all border border-border bg-background p-2 font-mono text-[0.6875rem]">{EXAMPLES[
            kind
          ].join('\n')}</pre>
      </section>
    </div>
  {/if}
</div>
