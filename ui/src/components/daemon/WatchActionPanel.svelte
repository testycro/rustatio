<script>
  // Properties of a watcher action block: what to do, and the settings of that rule.
  import { t } from '$lib/daemon/i18n.svelte.js';
  import { withCurrent } from '$lib/daemon/rules.js';
  import { WATCH_ACTIONS } from '$lib/daemon/watchRules.js';
  import { field } from '$lib/daemon/ui.js';

  let { data, edit, remember } = $props();

  const label = 'text-[0.6875rem] font-semibold uppercase tracking-wider text-muted-foreground';

  const text = (key, title, placeholder = '', mono = false) => ({ key, title, placeholder, mono });
  const SETTINGS = [
    text('strikes', 'wr_strikes_hint'),
    text('window', 'wr_window_hint'),
    text('duration', 'wr_duration_hint'),
    text('announce', 'wr_announce_hint'),
  ];
  const LABELS = {
    strikes: 'wr_strikes',
    window: 'wr_within',
    duration: 'wr_for',
    announce: 'wr_announce',
  };
</script>

<label class="mb-2 block text-xs">
  {t('wf_action')}
  <select
    class="{field} dm-tone dm-act-{data.action} mt-1 w-full font-semibold uppercase"
    value={data.action}
    onchange={e => {
      remember();
      edit({ action: e.currentTarget.value });
    }}
  >
    {#each withCurrent(WATCH_ACTIONS, data.action) as action (action)}
      <option value={action}>{action}</option>
    {/each}
  </select>
</label>

<label class="mb-2 block text-xs">
  Tags
  <input
    type="text"
    class="{field} mt-1 w-full"
    value={data.tags}
    placeholder={data.action === 'addtags' ? t('wr_ph_tags') : 'Err {time}'}
    title={t('wr_tags_hint')}
    onfocus={remember}
    oninput={e => edit({ tags: e.currentTarget.value })}
  />
  <span class="mt-0.5 block text-[0.6875rem] text-muted-foreground">{t('wr_tags_hint')}</span>
</label>

<div class="{label} mb-1">{t('wr_strikes')}</div>
{#each SETTINGS as setting (setting.key)}
  <label class="mb-1 flex items-center gap-2 text-xs">
    <span class="w-20 shrink-0 text-muted-foreground">{t(LABELS[setting.key])}</span>
    <input
      type="text"
      class="{field} min-w-0 flex-1"
      value={data[setting.key]}
      title={t(setting.title)}
      onfocus={remember}
      oninput={e => edit({ [setting.key]: e.currentTarget.value })}
    />
  </label>
{/each}

<div class="{label} mb-1 mt-2">{t('wr_keywords')}</div>
{#each [['announce_on', 'wr_announce_on', 'wr_announce_on_hint'], ['reset_on', 'wr_reset_on', 'wr_reset_on_hint']] as [key, name, hint] (key)}
  <label class="mb-1 block text-xs">
    <span class="text-muted-foreground">{t(name)}</span>
    <input
      type="text"
      class="{field} w-full font-mono"
      value={data[key]}
      placeholder={t('wr_none')}
      title={t(hint)}
      onfocus={remember}
      oninput={e => edit({ [key]: e.currentTarget.value })}
    />
  </label>
{/each}
