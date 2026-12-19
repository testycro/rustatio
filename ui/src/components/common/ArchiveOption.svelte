<script>
  import { t } from '$lib/i18n/index.js';
  import { getRunMode } from '$lib/api.js';
  import { archiveSettings } from '$lib/core/archiveSettings.js';
  import { FolderOpen } from '@lucide/svelte';
  import FolderBrowser from '../grid/FolderBrowser.svelte';

  let { idPrefix = 'archive' } = $props();

  const runMode = getRunMode();
  // Browser-only (WASM) mode has no torrent files on disk
  const supported = runMode !== 'wasm';

  let browserOpen = $state(false);
  let browseError = $state('');

  async function browse() {
    browseError = '';
    if (runMode !== 'desktop') {
      // Server mode: browse the folders of the server
      browserOpen = true;
      return;
    }
    try {
      const { open } = await import('@tauri-apps/plugin-dialog');
      const selected = await open({
        directory: true,
        multiple: false,
        defaultPath: $archiveSettings.dir.trim() || undefined,
      });
      const value = Array.isArray(selected) ? selected[0] : selected;
      if (value) $archiveSettings.dir = String(value);
    } catch (e) {
      console.error('Failed to pick archive folder:', e);
      browseError = e?.message || t('Failed to open the folder picker');
    }
  }

  function handleFolderSelected(path) {
    $archiveSettings.dir = path;
  }
</script>

{#if supported}
  <div class="mt-3 space-y-1.5">
    <label class="flex cursor-pointer items-center gap-2">
      <input
        id="{idPrefix}-enabled"
        type="checkbox"
        bind:checked={$archiveSettings.enabled}
        class="h-3.5 w-3.5 cursor-pointer rounded-none border-input accent-primary"
      />
      <span class="text-xs text-foreground"
        >{t('Also archive the torrent file (if it exists)')}</span
      >
    </label>

    {#if $archiveSettings.enabled}
      <div class="flex gap-1.5">
        <input
          id="{idPrefix}-dir"
          type="text"
          bind:value={$archiveSettings.dir}
          placeholder={t('Archive folder, e.g. /data/archive')}
          aria-label={t('Archive folder')}
          aria-invalid={!$archiveSettings.dir.trim()}
          spellcheck="false"
          autocomplete="off"
          class="min-w-0 flex-1 border border-border bg-background px-2 py-1 text-xs text-foreground outline-none focus:border-primary"
        />
        <button
          type="button"
          onclick={browse}
          class="inline-flex shrink-0 cursor-pointer items-center gap-1 border border-border px-2 py-1 text-[0.6875rem] font-medium text-foreground transition-colors hover:bg-muted"
          title={t('Browse for the archive folder')}
        >
          <FolderOpen size={12} />
          {t('Browse')}
        </button>
      </div>
      {#if browseError}
        <p class="text-[0.6875rem] leading-4 text-stat-danger">{browseError}</p>
      {/if}
      <p class="text-[0.6875rem] leading-4 text-muted-foreground">
        {t(
          'Absolute path, outside the watch folder. Only torrents loaded from the watch folder have a file to archive.'
        )}
      </p>
    {/if}
  </div>
{/if}

{#if supported && runMode !== 'desktop'}
  <FolderBrowser
    bind:isOpen={browserOpen}
    onSelect={handleFolderSelected}
    startPath={$archiveSettings.dir}
  />
{/if}
